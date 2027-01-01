//! High-throughput file copy engine used by [`crate::ops`].
//!
//! Strategy (hybrid):
//! - **Windows, large files (`>= 4 MiB`)**: native `CopyFileExW` with `COPY_FILE_NO_BUFFERING`
//!   and `COPY_FILE_FAIL_IF_EXISTS`. Bypassing the Windows Cache Manager prevents dirty-page
//!   flush stalls (the classic USB HDD sawtooth drop to 0 MB/s) and uses Windows' internal
//!   overlapped async I/O. Falls back to the pipelined copier if a virtual/network filesystem
//!   rejects `COPY_FILE_NO_BUFFERING`.
//! - **Cross-platform, medium/large files (`>= 2 MiB`)**: 2-thread producer–consumer ring-buffer
//!   pipeline (`4 × 2 MiB` reusable buffers) so source reads and destination writes overlap in
//!   parallel, keeping both disks busy.
//! - **Small files (`< 2 MiB`)**: single-threaded copy using a caller-owned reusable `256 KiB`
//!   buffer (zero per-file allocations, zero thread-spawn overhead), with `FILE_FLAG_SEQUENTIAL_SCAN`
//!   on Windows and destination pre-allocation via `set_len`.

use crate::ops::{OpError, Progress};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(windows)]
const WIN_NO_BUFFERING_THRESHOLD: u64 = 4 * 1024 * 1024;
const PIPELINE_THRESHOLD: u64 = 2 * 1024 * 1024;
const PIPELINE_CHUNK_SIZE: usize = 1024 * 1024;
const PIPELINE_BUFFERS: usize = 4;
pub(crate) const SMALL_BUF_SIZE: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(40);

fn io_err<T>(path: &Path, r: io::Result<T>) -> Result<T, OpError> {
    r.map_err(|source| OpError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), OpError> {
    if cancel.load(Ordering::Relaxed) {
        Err(OpError::Cancelled)
    } else {
        Ok(())
    }
}

fn open_source(src: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        opts.custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
    }
    opts.open(src)
}

/// Copies a single regular file from `src` to `dest` (which must not exist).
/// Updates `prog` and invokes `on_progress` (throttled during the copy, always called on completion).
pub(crate) fn copy_file(
    src: &Path,
    dest: &Path,
    meta: &fs::Metadata,
    small_buf: &mut Vec<u8>,
    cancel: &AtomicBool,
    prog: &mut Progress,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<(), OpError> {
    check_cancel(cancel)?;
    prog.current = src.to_path_buf();
    let len = meta.len();

    #[cfg(windows)]
    if len >= WIN_NO_BUFFERING_THRESHOLD {
        match copy_file_windows_unbuffered(src, dest, len, cancel, prog, on_progress) {
            Ok(()) => return Ok(()),
            Err(WinCopyErr::Unsupported) => {
                // Fall through to the pipelined copier (e.g. virtual/network FS that
                // rejects COPY_FILE_NO_BUFFERING).
            }
            Err(WinCopyErr::Op(e)) => return Err(e),
        }
    }

    if len >= PIPELINE_THRESHOLD {
        copy_file_pipelined(src, dest, meta, cancel, prog, on_progress)
    } else {
        copy_file_small(src, dest, meta, small_buf, cancel, prog, on_progress)
    }
}

/// Single-threaded fast path for small files (`< 2 MiB`) using a reusable buffer.
fn copy_file_small(
    src: &Path,
    dest: &Path,
    meta: &fs::Metadata,
    buf: &mut Vec<u8>,
    cancel: &AtomicBool,
    prog: &mut Progress,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<(), OpError> {
    let mut input = io_err(src, open_source(src))?;
    let mut output = io_err(
        dest,
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest),
    )?;
    let len = meta.len();
    if len > 0 {
        let _ = output.set_len(len);
    }
    if buf.len() < SMALL_BUF_SIZE {
        buf.resize(SMALL_BUF_SIZE, 0);
    }

    let mut last_emit: Option<Instant> = None;
    let result = (|| -> Result<(), OpError> {
        loop {
            check_cancel(cancel)?;
            let n = io_err(src, input.read(buf))?;
            if n == 0 {
                break;
            }
            io_err(dest, output.write_all(&buf[..n]))?;
            prog.bytes_done += n as u64;
            let now = Instant::now();
            if last_emit.is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL) {
                on_progress(prog);
                last_emit = Some(now);
            }
        }
        check_cancel(cancel)?;
        io_err(dest, output.flush())
    })();

    finish_output(dest, output, meta, result)?;
    on_progress(prog);
    Ok(())
}

/// 2-thread producer–consumer ring-buffer copier for medium/large files (`>= 2 MiB`).
/// Overlaps source reads with destination writes so both drives stay busy.
fn copy_file_pipelined(
    src: &Path,
    dest: &Path,
    meta: &fs::Metadata,
    cancel: &AtomicBool,
    prog: &mut Progress,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<(), OpError> {
    let mut input = io_err(src, open_source(src))?;
    let mut output = io_err(
        dest,
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest),
    )?;
    let len = meta.len();
    if len > 0 {
        let _ = output.set_len(len);
    }

    let result: Result<(), OpError> = std::thread::scope(|scope| {
        let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
        let (filled_tx, filled_rx) = mpsc::channel::<Result<(Vec<u8>, usize), io::Error>>();

        for _ in 0..PIPELINE_BUFFERS {
            let _ = free_tx.send(vec![0u8; PIPELINE_CHUNK_SIZE]);
        }

        scope.spawn(move || {
            while let Ok(mut buf) = free_rx.recv() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                // Fill the buffer up to capacity (or EOF) so the writer gets large contiguous writes.
                let mut total = 0;
                while total < buf.len() {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    match input.read(&mut buf[total..]) {
                        Ok(0) => break,
                        Ok(n) => total += n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            let _ = filled_tx.send(Err(e));
                            return;
                        }
                    }
                }
                if total == 0 {
                    break;
                }
                if filled_tx.send(Ok((buf, total))).is_err() {
                    break;
                }
            }
        });

        let mut last_emit: Option<Instant> = None;
        let write_res = (|| -> Result<(), OpError> {
            while let Ok(item) = filled_rx.recv() {
                check_cancel(cancel)?;
                let (buf, n) = match item {
                    Ok(pair) => pair,
                    Err(e) => return io_err(src, Err(e)),
                };
                io_err(dest, output.write_all(&buf[..n]))?;
                prog.bytes_done += n as u64;
                let now = Instant::now();
                if last_emit.is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL) {
                    on_progress(prog);
                    last_emit = Some(now);
                }
                let _ = free_tx.send(buf);
            }
            check_cancel(cancel)?;
            io_err(dest, output.flush())
        })();

        // Drop channels before the scope joins the reader thread so it unblocks immediately on error/cancel.
        drop(free_tx);
        drop(filled_rx);
        write_res
    });

    finish_output(dest, output, meta, result)?;
    on_progress(prog);
    Ok(())
}

fn finish_output(
    dest: &Path,
    output: fs::File,
    meta: &fs::Metadata,
    result: Result<(), OpError>,
) -> Result<(), OpError> {
    if result.is_ok()
        && let Ok(t) = meta.modified()
    {
        let _ = output.set_modified(t);
    }
    drop(output);
    if let Err(e) = result {
        let _ = fs::remove_file(dest); // never leave a half-written file behind
        return Err(e);
    }
    let _ = fs::set_permissions(dest, meta.permissions());
    Ok(())
}

#[cfg(windows)]
enum WinCopyErr {
    Unsupported,
    Op(OpError),
}

#[cfg(windows)]
fn copy_file_windows_unbuffered(
    src: &Path,
    dest: &Path,
    file_len: u64,
    cancel: &AtomicBool,
    prog: &mut Progress,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<(), WinCopyErr> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    const COPY_FILE_FAIL_IF_EXISTS: u32 = 0x0000_0001;
    const COPY_FILE_NO_BUFFERING: u32 = 0x0000_1000;
    const PROGRESS_CONTINUE: u32 = 0;
    const PROGRESS_CANCEL: u32 = 1;
    const ERROR_NOT_SUPPORTED: i32 = 50;
    const ERROR_INVALID_PARAMETER: i32 = 87;
    const ERROR_REQUEST_ABORTED: i32 = 1235;

    type LpProgressRoutine = unsafe extern "system" fn(
        total_file_size: i64,
        total_bytes_transferred: i64,
        stream_size: i64,
        stream_bytes_transferred: i64,
        stream_number: u32,
        callback_reason: u32,
        source_file: *mut c_void,
        dest_file: *mut c_void,
        data: *mut c_void,
    ) -> u32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CopyFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            lp_progress_routine: Option<LpProgressRoutine>,
            lp_data: *mut c_void,
            pb_cancel: *mut i32,
            dw_copy_flags: u32,
        ) -> i32;
    }

    struct Ctx<'a> {
        cancel: &'a AtomicBool,
        base_bytes: u64,
        last_transferred: u64,
        last_emit: Instant,
        prog: &'a mut Progress,
        on_progress: &'a mut dyn FnMut(&Progress),
    }

    unsafe extern "system" fn progress_cb(
        _total_file_size: i64,
        total_bytes_transferred: i64,
        _stream_size: i64,
        _stream_bytes_transferred: i64,
        _stream_number: u32,
        _callback_reason: u32,
        _source_file: *mut c_void,
        _dest_file: *mut c_void,
        data: *mut c_void,
    ) -> u32 {
        let res = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `data` points to `Ctx` on the caller's stack for the duration of `CopyFileExW`.
            let ctx = unsafe { &mut *(data as *mut Ctx<'_>) };
            if ctx.cancel.load(Ordering::Relaxed) {
                return PROGRESS_CANCEL;
            }
            let transferred = total_bytes_transferred.max(0) as u64;
            if transferred > ctx.last_transferred {
                ctx.last_transferred = transferred;
                ctx.prog.bytes_done = ctx.base_bytes + transferred;
                if ctx.last_emit.elapsed() >= PROGRESS_INTERVAL {
                    (ctx.on_progress)(ctx.prog);
                    ctx.last_emit = Instant::now();
                }
            }
            PROGRESS_CONTINUE
        }));
        res.unwrap_or(PROGRESS_CANCEL)
    }

    let to_wide = |p: &Path| -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let src_w = to_wide(src);
    let dest_w = to_wide(dest);

    let base_bytes = prog.bytes_done;
    let mut ctx = Ctx {
        cancel,
        base_bytes,
        last_transferred: 0,
        last_emit: Instant::now(),
        prog,
        on_progress,
    };
    let mut win_cancel: i32 = 0;

    // SAFETY: `src_w` and `dest_w` are null-terminated UTF-16 strings; `ctx` and `win_cancel`
    // live on the stack for the entire synchronous `CopyFileExW` call.
    let ok = unsafe {
        CopyFileExW(
            src_w.as_ptr(),
            dest_w.as_ptr(),
            Some(progress_cb),
            (&mut ctx as *mut Ctx<'_>).cast::<c_void>(),
            &mut win_cancel,
            COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_NO_BUFFERING,
        )
    };

    if ok != 0 {
        let final_transferred = ctx.last_transferred.max(file_len);
        ctx.prog.bytes_done = base_bytes + final_transferred;
        (ctx.on_progress)(ctx.prog);
        return Ok(());
    }

    let err = io::Error::last_os_error();
    let code = err.raw_os_error();
    if cancel.load(Ordering::Relaxed) || code == Some(ERROR_REQUEST_ABORTED) {
        let _ = fs::remove_file(dest);
        return Err(WinCopyErr::Op(OpError::Cancelled));
    }
    if matches!(code, Some(ERROR_NOT_SUPPORTED | ERROR_INVALID_PARAMETER)) {
        let _ = fs::remove_file(dest);
        // Reset progress to before this file so the fallback starts cleanly.
        ctx.prog.bytes_done = base_bytes;
        return Err(WinCopyErr::Unsupported);
    }
    let _ = fs::remove_file(dest);
    Err(WinCopyErr::Op(OpError::Io {
        path: dest.to_path_buf(),
        source: err,
    }))
}
