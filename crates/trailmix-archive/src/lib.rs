//! Zip support: compress files and folders, extract archives safely.
//!
//! Extraction treats every archive as hostile: entries that would land outside the destination
//! (`../x`, absolute paths) are skipped, symlink entries are never created, setuid/setgid bits
//! are dropped, and an entry that turns out larger than it declared aborts the extraction.
//! Both directions write to a temporary name and rename on success, so a cancelled or failed
//! job leaves nothing behind.

mod rar;

use jiff::civil::DateTime as Civil;
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};
use trailmix_core::ops::{OpError, Progress, total_bytes, unique_path};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime as ZipTime, ZipArchive, ZipWriter};

const BUF: usize = 256 * 1024;
const EXTRACT_BUF: usize = 512 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

fn io_err<T>(path: &Path, r: io::Result<T>) -> Result<T, OpError> {
    r.map_err(|source| OpError::Io {
        path: path.to_path_buf(),
        source,
    })
}
fn zip_err<T>(path: &Path, r: zip::result::ZipResult<T>) -> Result<T, OpError> {
    r.map_err(|e| OpError::Io {
        path: path.to_path_buf(),
        source: io::Error::other(e.to_string()),
    })
}

/// What an extraction did and what it refused to do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExtractReport {
    pub files: usize,
    pub dirs: usize,
    /// Symlink entries (never created).
    pub skipped_links: usize,
    /// Entries whose path would escape the destination.
    pub skipped_unsafe: usize,
}

/// `name.zip` for one source, `Archive.zip` for several.
pub fn default_zip_name(sources: &[PathBuf]) -> String {
    match sources {
        [one] => format!(
            "{}.zip",
            one.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Archive".into())
        ),
        _ => "Archive.zip".into(),
    }
}

/// The folder an archive extracts into: its name without `.zip`, made unique.
pub fn extraction_dir(zip: &Path, parent: &Path) -> PathBuf {
    let stem = zip
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Extracted".into());
    unique_path(parent, &stem)
}

pub fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

pub fn is_rar(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rar"))
}

pub fn is_archive(path: &Path) -> bool {
    is_zip(path) || is_rar(path)
}

// ---- time conversion (zip stores local civil time without a zone)

fn to_zip_time(t: SystemTime) -> Option<ZipTime> {
    let ts = jiff::Timestamp::try_from(t).ok()?;
    let z = ts.to_zoned_datetime(trailmix_core::fmt::system_zone().clone());
    ZipTime::from_date_and_time(
        u16::try_from(z.year()).ok()?,
        z.month() as u8,
        z.day() as u8,
        z.hour() as u8,
        z.minute() as u8,
        z.second() as u8,
    )
    .ok()
}

fn from_zip_time(t: ZipTime) -> Option<SystemTime> {
    let civil = Civil::new(
        t.year() as i16,
        t.month() as i8,
        t.day() as i8,
        t.hour() as i8,
        t.minute() as i8,
        t.second() as i8,
        0,
    )
    .ok()?;
    let ts = civil
        .to_zoned_datetime(trailmix_core::fmt::system_zone().clone())
        .ok()?
        .timestamp();
    SystemTime::try_from(ts).ok()
}

struct Pump<'a> {
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(&Progress),
    prog: Progress,
}

impl Pump<'_> {
    fn check(&self) -> Result<(), OpError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(OpError::Cancelled)
        } else {
            Ok(())
        }
    }
    fn advance(&mut self, n: u64, current: &Path) {
        self.prog.bytes_done += n;
        if self.prog.current != current {
            self.prog.current = current.to_path_buf();
        }
        (self.progress)(&self.prog);
    }
}

// ---------------------------------------------------------------- compress

/// Compresses `sources` into the new file `dest` (which must not exist). Entries are named
/// relative to each source's parent, so a folder `Photos` is stored as `Photos/...`.
/// Symlinks are skipped (their count is returned), never followed.
pub fn compress(
    sources: &[PathBuf],
    dest: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<usize, OpError> {
    if dest.exists() {
        return Err(OpError::Invalid(format!(
            "{} already exists",
            dest.display()
        )));
    }
    let partial = dest.with_file_name(format!(
        ".{}.partial",
        dest.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let total = sources.iter().map(|s| total_bytes(s)).sum();
    let mut pump = Pump {
        cancel,
        progress,
        prog: Progress {
            bytes_total: total,
            ..Default::default()
        },
    };
    let result = (|| {
        let file = io_err(
            &partial,
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&partial),
        )?;
        let mut zw = ZipWriter::new(file);
        let mut skipped = 0;
        for src in sources {
            let base = src.parent().unwrap_or(Path::new(""));
            add_tree(&mut zw, src, base, &partial, &mut pump, &mut skipped)?;
        }
        let file = zip_err(dest, zw.finish())?;
        io_err(&partial, file.sync_all())?;
        Ok(skipped)
    })();
    match result {
        Ok(skipped) => {
            io_err(dest, fs::rename(&partial, dest))?;
            Ok(skipped)
        }
        Err(e) => {
            let _ = fs::remove_file(&partial);
            Err(e)
        }
    }
}

/// Zip entry names always use `/`, whatever the platform.
fn entry_name(path: &Path, base: &Path) -> Result<String, OpError> {
    let rel = path.strip_prefix(base).unwrap_or(path);
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() {
        return Err(OpError::Invalid(format!(
            "cannot archive {}",
            path.display()
        )));
    }
    Ok(parts.join("/"))
}

fn add_tree(
    zw: &mut ZipWriter<fs::File>,
    path: &Path,
    base: &Path,
    partial: &Path,
    pump: &mut Pump,
    skipped: &mut usize,
) -> Result<(), OpError> {
    pump.check()?;
    let meta = io_err(path, fs::symlink_metadata(path))?;
    if meta.file_type().is_symlink() {
        *skipped += 1;
        return Ok(());
    }
    let name = entry_name(path, base)?;
    let mut opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(meta.len() > u32::MAX as u64);
    if let Some(t) = meta.modified().ok().and_then(to_zip_time) {
        opts = opts.last_modified_time(t);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        opts = opts.unix_permissions(meta.permissions().mode() & 0o777);
    }
    if meta.is_dir() {
        zip_err(path, zw.add_directory(format!("{name}/"), opts))?;
        let mut kids: Vec<_> = io_err(path, fs::read_dir(path))?
            .flatten()
            .map(|e| e.path())
            .collect();
        kids.sort();
        for k in kids {
            if k != partial {
                add_tree(zw, &k, base, partial, pump, skipped)?;
            }
        }
    } else if meta.is_file() {
        zip_err(path, zw.start_file(name, opts))?;
        let mut f = io_err(path, fs::File::open(path))?;
        let mut buf = vec![0u8; BUF];
        loop {
            pump.check()?;
            let n = io_err(path, f.read(&mut buf))?;
            if n == 0 {
                break;
            }
            io_err(path, zw.write_all(&buf[..n]))?;
            pump.advance(n as u64, path);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- extract

/// Extracts `archive_path` (`.zip` or `.rar`) into the new folder `dest` (which must not exist).
pub fn extract(
    zip_path: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ExtractReport, OpError> {
    if is_rar(zip_path) {
        return rar::extract_rar(zip_path, dest, cancel, progress);
    }
    extract_zip_impl(zip_path, dest, None, None, cancel, progress)
}

/// Extracts a ZIP archive (never RAR) enforcing strict uncompressed byte and entry-count caps.
pub fn extract_zip_bounded(
    zip_path: &Path,
    dest: &Path,
    max_bytes: u64,
    max_entries: usize,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ExtractReport, OpError> {
    if is_rar(zip_path) {
        return Err(OpError::Invalid(
            "RAR archives are not allowed for bounded extraction".into(),
        ));
    }
    extract_zip_impl(
        zip_path,
        dest,
        Some(max_bytes),
        Some(max_entries),
        cancel,
        progress,
    )
}

fn extract_zip_impl(
    zip_path: &Path,
    dest: &Path,
    max_bytes: Option<u64>,
    max_entries: Option<usize>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ExtractReport, OpError> {
    if dest.exists() {
        return Err(OpError::Invalid(format!(
            "{} already exists",
            dest.display()
        )));
    }
    let file = io_err(zip_path, fs::File::open(zip_path))?;
    let mut archive = zip_err(
        zip_path,
        ZipArchive::new(BufReader::with_capacity(BUF, file)),
    )?;
    if let Some(limit) = max_entries
        && archive.len() > limit
    {
        return Err(OpError::Invalid(format!(
            "archive has too many entries (limit {limit})"
        )));
    }
    let mut report = ExtractReport::default();
    let mut dirs: HashSet<PathBuf> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut files: Vec<(usize, PathBuf, u64)> = Vec::new();
    let mut total: u64 = 0;

    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(OpError::Cancelled);
        }
        let entry = zip_err(zip_path, archive.by_index_raw(i))?;
        // Normalize and reject any `..`, `.`, drive prefix, or absolute path.
        let Some(rel) = entry.enclosed_name().and_then(|p| rar::safe_rel_path(&p)) else {
            report.skipped_unsafe += 1;
            continue;
        };
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            report.skipped_links += 1;
            continue;
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            dirs.insert(out);
            report.dirs += 1;
        } else {
            let dedup_key = if cfg!(any(windows, target_os = "macos")) {
                rel.to_string_lossy().to_lowercase()
            } else {
                rel.to_string_lossy().into_owned()
            };
            if !seen_files.insert(dedup_key) {
                continue;
            }
            let sz = entry.size();
            if sz == u64::MAX {
                return Err(OpError::Invalid(
                    "archive declares an invalid file size".into(),
                ));
            }
            total = total
                .checked_add(sz)
                .ok_or_else(|| OpError::Invalid("archive uncompressed size overflows".into()))?;
            if let Some(limit) = max_bytes
                && total > limit
            {
                return Err(OpError::Invalid(format!(
                    "archive uncompressed size exceeds limit ({} MiB)",
                    limit / (1024 * 1024)
                )));
            }
            if let Some(parent) = out.parent() {
                dirs.insert(parent.to_path_buf());
            }
            files.push((i, rel, sz));
        }
    }
    drop(archive);

    if let Some(parent) = dest.parent()
        && let Some(sp) = trailmix_core::places::space_of(parent)
        && total > sp.free
    {
        return Err(OpError::Invalid(
            "archive requires more free space than available on this drive".into(),
        ));
    }

    io_err(dest, fs::create_dir(dest))?;
    let result = extract_entries(
        zip_path, dest, dirs, files, total, max_bytes, report, cancel, progress,
    );
    if result.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn extract_entries(
    zip_path: &Path,
    dest: &Path,
    dirs: HashSet<PathBuf>,
    mut files: Vec<(usize, PathBuf, u64)>,
    total: u64,
    max_bytes: Option<u64>,
    mut report: ExtractReport,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ExtractReport, OpError> {
    for d in dirs {
        if cancel.load(Ordering::Relaxed) {
            return Err(OpError::Cancelled);
        }
        io_err(&d, fs::create_dir_all(&d))?;
    }

    // Start the biggest files first so no single large entry dominates the tail.
    files.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));

    progress(&Progress {
        bytes_done: 0,
        bytes_total: total,
        current: dest.to_path_buf(),
    });

    if files.is_empty() {
        return Ok(report);
    }

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 8)
        .min(files.len());
    let next = AtomicUsize::new(0);
    let bytes_done = AtomicU64::new(0);
    let aborted = AtomicBool::new(false);
    let remaining = AtomicUsize::new(workers);
    let first_err: Mutex<Option<OpError>> = Mutex::new(None);
    let current_path: Mutex<PathBuf> = Mutex::new(dest.to_path_buf());

    let record_err = |e: OpError| {
        aborted.store(true, Ordering::Relaxed);
        let mut slot = first_err.lock().unwrap();
        if slot.is_none() {
            *slot = Some(e);
        }
    };

    std::thread::scope(|s| {
        for _ in 0..workers {
            let files = &files;
            let next = &next;
            let bytes_done = &bytes_done;
            let aborted = &aborted;
            let remaining = &remaining;
            let current_path = &current_path;
            let record_err = &record_err;
            s.spawn(move || {
                struct Dec<'a>(&'a AtomicUsize);
                impl Drop for Dec<'_> {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::Release);
                    }
                }
                let _guard = Dec(remaining);

                let file = match io_err(zip_path, fs::File::open(zip_path)) {
                    Ok(f) => f,
                    Err(e) => return record_err(e),
                };
                let mut local_archive = match zip_err(
                    zip_path,
                    ZipArchive::new(BufReader::with_capacity(EXTRACT_BUF, file)),
                ) {
                    Ok(a) => a,
                    Err(e) => return record_err(e),
                };
                let mut buf = vec![0u8; EXTRACT_BUF];

                loop {
                    if cancel.load(Ordering::Relaxed) {
                        record_err(OpError::Cancelled);
                        return;
                    }
                    if aborted.load(Ordering::Relaxed) {
                        return;
                    }
                    let idx = next.fetch_add(1, Ordering::Relaxed);
                    if idx >= files.len() {
                        return;
                    }
                    let (entry_index, ref rel, _) = files[idx];
                    let res = (|| -> Result<(), OpError> {
                        let mut entry = zip_err(zip_path, local_archive.by_index(entry_index))?;
                        let out = dest.join(rel);
                        let declared = entry.size();
                        let mut f = io_err(
                            &out,
                            fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&out),
                        )?;
                        if let Ok(mut cur) = current_path.try_lock() {
                            *cur = out.clone();
                        }
                        let mut written: u64 = 0;
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                return Err(OpError::Cancelled);
                            }
                            if aborted.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            let n = io_err(&out, entry.read(&mut buf))?;
                            if n == 0 {
                                break;
                            }
                            written += n as u64;
                            if written > declared {
                                return Err(OpError::Invalid(format!(
                                    "`{}` is larger than the archive says it is: refusing to continue",
                                    rel.display()
                                )));
                            }
                            let done_now = bytes_done.fetch_add(n as u64, Ordering::Relaxed)
                                .saturating_add(n as u64);
                            if let Some(limit) = max_bytes
                                && done_now > limit
                            {
                                return Err(OpError::Invalid(format!(
                                    "archive uncompressed size exceeds limit ({} MiB)",
                                    limit / (1024 * 1024)
                                )));
                            }
                            io_err(&out, f.write_all(&buf[..n]))?;
                        }
                        if let Some(t) = entry.last_modified().and_then(from_zip_time) {
                            let _ = f.set_modified(t);
                        }
                        drop(f);
                        #[cfg(unix)]
                        if let Some(mode) = entry.unix_mode() {
                            use std::os::unix::fs::PermissionsExt;
                            // Permission bits only: setuid, setgid and sticky never come out of an archive.
                            let _ = fs::set_permissions(
                                &out,
                                fs::Permissions::from_mode(mode & 0o777),
                            );
                        }
                        Ok(())
                    })();
                    if let Err(e) = res {
                        record_err(e);
                        return;
                    }
                }
            });
        }

        // Report progress solely from the calling thread so `progress` does not need to be `Send`.
        let mut last_reported = 0u64;
        while remaining.load(Ordering::Acquire) > 0 {
            std::thread::sleep(PROGRESS_INTERVAL);
            let done = bytes_done.load(Ordering::Relaxed);
            if done > last_reported {
                last_reported = done;
                let cur = current_path.lock().unwrap().clone();
                progress(&Progress {
                    bytes_done: done,
                    bytes_total: total,
                    current: cur,
                });
            }
        }
    });

    if let Some(e) = first_err.into_inner().unwrap() {
        return Err(e);
    }

    progress(&Progress {
        bytes_done: bytes_done.load(Ordering::Relaxed),
        bytes_total: total,
        current: dest.to_path_buf(),
    });
    report.files = files.len();
    Ok(report)
}
