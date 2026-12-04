//! Zip support: compress files and folders, extract archives safely.
//!
//! Extraction treats every archive as hostile: entries that would land outside the destination
//! (`../x`, absolute paths) are skipped, symlink entries are never created, setuid/setgid bits
//! are dropped, and an entry that turns out larger than it declared aborts the extraction.
//! Both directions write to a temporary name and rename on success, so a cancelled or failed
//! job leaves nothing behind.

use jiff::civil::DateTime as Civil;
use jiff::tz::TimeZone;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use trailmix_core::ops::{OpError, Progress, unique_path};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime as ZipTime, ZipArchive, ZipWriter};

const BUF: usize = 256 * 1024;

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
        .to_zoned_datetime(TimeZone::system())
        .ok()?
        .timestamp();
    SystemTime::try_from(ts).ok()
}

fn total_bytes(p: &Path) -> u64 {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| total_bytes(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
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

/// Extracts `zip_path` into the new folder `dest` (which must not exist).
pub fn extract(
    zip_path: &Path,
    dest: &Path,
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
    let mut archive = zip_err(zip_path, ZipArchive::new(file))?;
    let total = (0..archive.len())
        .filter_map(|i| archive.by_index_raw(i).ok().map(|e| e.size()))
        .sum();
    let mut pump = Pump {
        cancel,
        progress,
        prog: Progress {
            bytes_total: total,
            ..Default::default()
        },
    };
    io_err(dest, fs::create_dir(dest))?;
    let result = extract_entries(&mut archive, dest, zip_path, &mut pump);
    if result.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    result
}

fn extract_entries(
    archive: &mut ZipArchive<fs::File>,
    dest: &Path,
    zip_path: &Path,
    pump: &mut Pump,
) -> Result<ExtractReport, OpError> {
    let mut report = ExtractReport::default();
    for i in 0..archive.len() {
        pump.check()?;
        let mut entry = zip_err(zip_path, archive.by_index(i))?;
        // `enclosed_name` is None for absolute paths and anything that climbs out with `..`.
        let Some(rel) = entry.enclosed_name() else {
            report.skipped_unsafe += 1;
            continue;
        };
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            report.skipped_links += 1;
            continue;
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            io_err(&out, fs::create_dir_all(&out))?;
            report.dirs += 1;
            continue;
        }
        if let Some(parent) = out.parent() {
            io_err(parent, fs::create_dir_all(parent))?;
        }
        let declared = entry.size();
        let mut f = io_err(
            &out,
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&out),
        )?;
        let mut buf = vec![0u8; BUF];
        let mut written: u64 = 0;
        loop {
            pump.check()?;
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
            io_err(&out, f.write_all(&buf[..n]))?;
            pump.advance(n as u64, &out);
        }
        if let Some(t) = entry.last_modified().and_then(from_zip_time) {
            let _ = f.set_modified(t);
        }
        drop(f);
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            // Permission bits only: setuid, setgid and sticky never come out of an archive.
            let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode & 0o777));
        }
        report.files += 1;
    }
    Ok(report)
}
