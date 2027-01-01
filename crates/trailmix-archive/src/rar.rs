//! Safe RAR4 / RAR5 extraction using `unrar_sys` with live progress callbacks.
//!
//! Entries whose normalized path escapes `dest` (absolute paths, Windows drive prefixes, `..`)
//! are skipped rather than extracted, and redirect/symlink entries are never created. A
//! `UCM_PROCESSDATA` callback drives smooth mid-file progress updates, instant cancellation, and
//! declared-size overrun protection. Cancellation and errors close the archive handle and remove
//! the partial destination directory just like zip extraction.

use crate::ExtractReport;
use std::fs;
use std::io;
use std::os::raw::c_int;
use std::path::{Component, Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use trailmix_core::ops::{OpError, Progress};

const REPORT_STEP: u64 = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);
const ENCRYPTED_MSG: &str = "Password-protected RAR archives are not supported yet";

fn io_other(path: &Path, msg: String) -> OpError {
    OpError::Io {
        path: path.to_path_buf(),
        source: io::Error::other(msg),
    }
}

fn code_message(code: c_int, when: &str) -> String {
    match code {
        unrar_sys::ERAR_BAD_DATA if when == "open" => {
            "archive header is damaged or truncated".into()
        }
        unrar_sys::ERAR_BAD_DATA if when == "read" => "file header is damaged or truncated".into(),
        unrar_sys::ERAR_BAD_DATA => "corrupt or truncated data (CRC error)".into(),
        unrar_sys::ERAR_BAD_ARCHIVE => "not a valid RAR archive".into(),
        unrar_sys::ERAR_UNKNOWN_FORMAT => "unsupported or encrypted RAR format".into(),
        unrar_sys::ERAR_NO_MEMORY => "not enough memory".into(),
        unrar_sys::ERAR_EOPEN => "could not open archive or next volume".into(),
        unrar_sys::ERAR_ECREATE => "could not create output file".into(),
        unrar_sys::ERAR_ECLOSE => "could not close output file".into(),
        unrar_sys::ERAR_EREAD => "read error".into(),
        unrar_sys::ERAR_EWRITE => "write error".into(),
        unrar_sys::ERAR_EREFERENCE => "missing source file for reference record".into(),
        _ => format!("unrar error {code}"),
    }
}

fn open_err(path: &Path, code: c_int) -> OpError {
    if matches!(
        code,
        unrar_sys::ERAR_MISSING_PASSWORD | unrar_sys::ERAR_BAD_PASSWORD
    ) {
        OpError::Invalid(ENCRYPTED_MSG.into())
    } else {
        io_other(path, code_message(code, "open"))
    }
}

fn entry_size(header: &unrar_sys::HeaderDataEx) -> u64 {
    ((header.unp_size_high as u64) << 32) | (header.unp_size as u64)
}

fn header_filename(header: &unrar_sys::HeaderDataEx) -> PathBuf {
    let w = unsafe {
        widestring::WideCString::from_ptr_truncate(
            header.filename_w.as_ptr().cast(),
            header.filename_w.len(),
        )
    };
    PathBuf::from(w.to_os_string())
}

#[cfg(any(target_os = "linux", target_os = "netbsd"))]
fn to_rar_path(path: &Path) -> Result<std::ffi::CString, OpError> {
    std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| OpError::Invalid(format!("path contains a NUL byte: {}", path.display())))
}

#[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
fn to_rar_path(path: &Path) -> Result<widestring::WideCString, OpError> {
    widestring::WideCString::from_os_str(path)
        .map_err(|_| OpError::Invalid(format!("path contains a NUL byte: {}", path.display())))
}

#[cfg(any(target_os = "linux", target_os = "netbsd"))]
fn process_file(
    handle: *const unrar_sys::Handle,
    op: c_int,
    dest: Option<&Path>,
) -> Result<c_int, OpError> {
    let cdest = dest.map(to_rar_path).transpose()?;
    let ptr = cdest.as_ref().map_or(ptr::null(), |s| s.as_ptr());
    Ok(unsafe { unrar_sys::RARProcessFile(handle, op, ptr::null(), ptr) })
}

#[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
fn process_file(
    handle: *const unrar_sys::Handle,
    op: c_int,
    dest: Option<&Path>,
) -> Result<c_int, OpError> {
    let wdest = dest.map(to_rar_path).transpose()?;
    let ptr = wdest.as_ref().map_or(ptr::null(), |s| s.as_ptr().cast());
    Ok(unsafe { unrar_sys::RARProcessFileW(handle, op, ptr::null(), ptr) })
}

struct RarHandle(*const unrar_sys::Handle);

impl RarHandle {
    fn open(path: &Path, mode: u32) -> Result<Self, OpError> {
        let rar_path = to_rar_path(path)?;
        let mut data = unrar_sys::OpenArchiveDataEx::new(rar_path.as_ptr().cast(), mode);
        let handle = unsafe { unrar_sys::RAROpenArchiveEx(ptr::from_mut(&mut data)) };
        let wrapped = RarHandle(handle);
        let open_result = data.open_result as c_int;
        if open_result != unrar_sys::ERAR_SUCCESS || wrapped.0.is_null() {
            return Err(open_err(path, open_result));
        }
        if (data.flags & unrar_sys::ROADF_ENCHEADERS) != 0 {
            return Err(OpError::Invalid(ENCRYPTED_MSG.into()));
        }
        Ok(wrapped)
    }

    fn read_header(&self, rar_path: &Path) -> Result<Option<unrar_sys::HeaderDataEx>, OpError> {
        let mut header = unrar_sys::HeaderDataEx::default();
        let rc = unsafe { unrar_sys::RARReadHeaderEx(self.0, ptr::from_mut(&mut header)) };
        match rc {
            unrar_sys::ERAR_SUCCESS => Ok(Some(header)),
            unrar_sys::ERAR_END_ARCHIVE => Ok(None),
            other => Err(io_other(rar_path, code_message(other, "read"))),
        }
    }

    fn skip(&self, rar_path: &Path) -> Result<(), OpError> {
        let rc = process_file(self.0, unrar_sys::RAR_SKIP, None)?;
        if rc == unrar_sys::ERAR_SUCCESS {
            Ok(())
        } else {
            Err(io_other(rar_path, code_message(rc, "process")))
        }
    }
}

impl Drop for RarHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                unrar_sys::RARCloseArchive(self.0);
            }
        }
    }
}

struct CallbackState<'a> {
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(&Progress),
    prog: Progress,
    last_reported: u64,
    last_tick: Instant,
    entry_written: u64,
    entry_limit: u64,
    skipping: bool,
    aborted_cancel: bool,
    aborted_overrun: bool,
    aborted_password: bool,
    missing_volume: bool,
}

impl<'a> CallbackState<'a> {
    fn new(cancel: &'a AtomicBool, progress: &'a mut dyn FnMut(&Progress), total: u64) -> Self {
        CallbackState {
            cancel,
            progress,
            prog: Progress {
                bytes_total: total,
                ..Default::default()
            },
            last_reported: 0,
            last_tick: Instant::now()
                .checked_sub(PROGRESS_INTERVAL)
                .unwrap_or_else(Instant::now),
            entry_written: 0,
            entry_limit: 0,
            skipping: false,
            aborted_cancel: false,
            aborted_overrun: false,
            aborted_password: false,
            missing_volume: false,
        }
    }

    fn flush(&mut self) {
        if self.prog.bytes_done != self.last_reported {
            self.last_reported = self.prog.bytes_done;
            self.last_tick = Instant::now();
            (self.progress)(&self.prog);
        }
    }
}

extern "C" fn rar_callback(
    msg: unrar_sys::UINT,
    user_data: unrar_sys::LPARAM,
    _p1: unrar_sys::LPARAM,
    p2: unrar_sys::LPARAM,
) -> c_int {
    if user_data == 0 {
        return 0;
    }
    let state = unsafe { &mut *(user_data as *mut CallbackState<'_>) };
    match msg {
        unrar_sys::UCM_PROCESSDATA => {
            if state.cancel.load(Ordering::Relaxed) {
                state.aborted_cancel = true;
                return -1;
            }
            let chunk = if p2 > 0 { p2 as u64 } else { 0 };
            state.entry_written = state.entry_written.saturating_add(chunk);
            if state.skipping {
                if state.entry_written > state.entry_limit {
                    state.aborted_overrun = true;
                    return -1;
                }
                return 0;
            }
            state.prog.bytes_done = state.prog.bytes_done.saturating_add(chunk);
            if state.entry_written > state.entry_limit
                || state.prog.bytes_done > state.prog.bytes_total
            {
                state.aborted_overrun = true;
                return -1;
            }
            if state.prog.bytes_done.saturating_sub(state.last_reported) >= REPORT_STEP
                && state.last_tick.elapsed() >= PROGRESS_INTERVAL
            {
                state.last_reported = state.prog.bytes_done;
                state.last_tick = Instant::now();
                (state.progress)(&state.prog);
            }
            0
        }
        unrar_sys::UCM_CHANGEVOLUME | unrar_sys::UCM_CHANGEVOLUMEW => {
            if p2 == unrar_sys::RAR_VOL_ASK {
                state.missing_volume = true;
                -1
            } else {
                0
            }
        }
        unrar_sys::UCM_NEEDPASSWORD | unrar_sys::UCM_NEEDPASSWORDW => {
            state.aborted_password = true;
            -1
        }
        _ => 0,
    }
}

/// Validates and normalizes an archive entry path so it can never escape the extraction folder.
pub(crate) fn safe_rel_path(raw: &Path) -> Option<PathBuf> {
    let s = raw.to_string_lossy().replace('\\', "/");
    if s.is_empty() || s.starts_with('/') {
        return None;
    }
    // Reject Windows drive prefixes like `C:/...` on all platforms.
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let mut out = PathBuf::new();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    for comp in Path::new(&s).components() {
        match comp {
            Component::Normal(p) => {
                let part = p.to_string_lossy();
                if part.contains(':') || part.ends_with('.') || part.ends_with(' ') {
                    return None;
                }
                let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
                if RESERVED.contains(&stem.as_str()) {
                    return None;
                }
                out.push(p);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Extracts `rar_path` into the new folder `dest` (which must not exist).
pub(crate) fn extract_rar(
    rar_path: &Path,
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

    // First pass: measure total unpacked size and reject encrypted archives clearly.
    let mut total: u64 = 0;
    {
        let listing = RarHandle::open(rar_path, unrar_sys::RAR_OM_LIST)?;
        while let Some(header) = listing.read_header(rar_path)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(OpError::Cancelled);
            }
            if (header.flags & unrar_sys::RHDF_ENCRYPTED) != 0 {
                return Err(OpError::Invalid(ENCRYPTED_MSG.into()));
            }
            if (header.flags & unrar_sys::RHDF_DIRECTORY) == 0 && header.redir_type == 0 {
                let sz = entry_size(&header);
                if sz == u64::MAX {
                    return Err(OpError::Invalid(
                        "archive declares an unknown or invalid file size".into(),
                    ));
                }
                total = total.checked_add(sz).ok_or_else(|| {
                    OpError::Invalid("archive uncompressed size overflows".into())
                })?;
            }
            listing.skip(rar_path)?;
        }
    }

    if let Some(parent) = dest.parent()
        && let Some(sp) = trailmix_core::places::space_of(parent)
        && total > sp.free
    {
        return Err(OpError::Invalid(
            "archive requires more free space than available on this drive".into(),
        ));
    }

    fs::create_dir(dest).map_err(|source| OpError::Io {
        path: dest.to_path_buf(),
        source,
    })?;

    let mut state = CallbackState::new(cancel, progress, total);
    (state.progress)(&state.prog);

    let res = (|| -> Result<ExtractReport, OpError> {
        let mut report = ExtractReport::default();
        let archive = RarHandle::open(rar_path, unrar_sys::RAR_OM_EXTRACT)?;
        unsafe {
            unrar_sys::RARSetCallback(
                archive.0,
                Some(rar_callback),
                (&mut state as *mut CallbackState<'_>) as unrar_sys::LPARAM,
            );
        }
        while let Some(header) = archive.read_header(rar_path)? {
            if state.cancel.load(Ordering::Relaxed) {
                return Err(OpError::Cancelled);
            }
            if (header.flags & unrar_sys::RHDF_ENCRYPTED) != 0 {
                return Err(OpError::Invalid(ENCRYPTED_MSG.into()));
            }
            if header.redir_type != 0 {
                report.skipped_links += 1;
                state.skipping = true;
                state.entry_written = 0;
                state.entry_limit = entry_size(&header);
                archive.skip(rar_path)?;
                state.skipping = false;
                continue;
            }
            let raw_name = header_filename(&header);
            let Some(rel) = safe_rel_path(&raw_name) else {
                report.skipped_unsafe += 1;
                state.skipping = true;
                state.entry_written = 0;
                state.entry_limit = entry_size(&header);
                archive.skip(rar_path)?;
                state.skipping = false;
                continue;
            };
            let out = dest.join(&rel);
            if (header.flags & unrar_sys::RHDF_DIRECTORY) != 0 {
                fs::create_dir_all(&out).map_err(|source| OpError::Io {
                    path: out.clone(),
                    source,
                })?;
                report.dirs += 1;
                state.skipping = true;
                state.entry_written = 0;
                state.entry_limit = entry_size(&header);
                archive.skip(rar_path)?;
                state.skipping = false;
                continue;
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|source| OpError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            state.prog.current = out.clone();
            state.entry_written = 0;
            let sz = entry_size(&header);
            if sz == u64::MAX {
                return Err(OpError::Invalid(
                    "archive declares an unknown or invalid file size".into(),
                ));
            }
            state.entry_limit = sz;
            let rc = process_file(archive.0, unrar_sys::RAR_EXTRACT, Some(&out))?;
            if state.aborted_cancel {
                return Err(OpError::Cancelled);
            }
            if state.aborted_password {
                return Err(OpError::Invalid(ENCRYPTED_MSG.into()));
            }
            if state.aborted_overrun {
                return Err(OpError::Invalid(format!(
                    "`{}` is larger than the archive says it is: refusing to continue",
                    rel.display()
                )));
            }
            if state.missing_volume {
                return Err(io_other(
                    rar_path,
                    format!("missing next volume while extracting {}", rel.display()),
                ));
            }
            if rc != unrar_sys::ERAR_SUCCESS {
                let detail = match rc {
                    unrar_sys::ERAR_BAD_DATA => {
                        format!("corrupt or truncated data in {} (CRC error)", rel.display())
                    }
                    other => format!("{}: {}", rel.display(), code_message(other, "process")),
                };
                return Err(io_other(rar_path, detail));
            }
            state.flush();
            report.files += 1;
        }
        state.flush();
        Ok(report)
    })();

    // `archive` has been dropped above before cleaning up `dest`, so no open handle blocks removal.
    if res.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_rel_path_blocks_traversal_and_absolute_paths() {
        assert_eq!(
            safe_rel_path(Path::new("dir/file.txt")),
            Some(PathBuf::from("dir/file.txt"))
        );
        assert_eq!(
            safe_rel_path(Path::new(r"sub\nested.stl")),
            Some(PathBuf::from("sub/nested.stl"))
        );
        for bad in [
            "../escape.txt",
            "a/../../b",
            "/etc/passwd",
            r"\windows\system32\cmd.exe",
            r"C:\abs\file.txt",
            "",
        ] {
            assert_eq!(
                safe_rel_path(Path::new(bad)),
                None,
                "expected None for {bad}"
            );
        }
    }

    #[test]
    fn corrupt_rar_returns_error_and_leaves_no_dest() {
        let d = std::env::temp_dir().join(format!("tm-bad-rar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let bad = d.join("bad.rar");
        fs::write(&bad, b"not a rar archive").unwrap();
        let dest = d.join("out");
        let cancel = AtomicBool::new(false);
        assert!(extract_rar(&bad, &dest, &cancel, &mut |_| {}).is_err());
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
