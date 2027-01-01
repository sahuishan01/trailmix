//! High-throughput file copy engine used by [`crate::ops`].
//!
//! Strategy (FastCopy / TeraCopy style):
//! - **Windows, large files (`>= 4 MiB`)**: 2-thread producer–consumer ring-buffer pipeline
//!   (`8 × 1 MiB` 4 KiB-aligned buffers) with `FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN`
//!   on the source and `FILE_FLAG_NO_BUFFERING` on the destination. Bypassing the Windows Cache
//!   Manager eliminates dirty-page flush stalls (the USB HDD sawtooth drop to 0 MB/s) while
//!   owning the read/write loop delivers real-time ~25 Hz progress and instant mid-file
//!   cancellation. Falls back to the buffered pipeline if a filesystem rejects unbuffered I/O.
//! - **Medium files (`>= 2 MiB`) & non-Windows**: 2-thread producer–consumer ring-buffer pipeline
//!   (`8 × 1 MiB` reusable buffers) so reads and writes overlap in parallel.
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
const PIPELINE_BUFFERS: usize = 8;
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
        match copy_file_pipelined_unbuffered(src, dest, meta, cancel, prog, on_progress) {
            Ok(()) => return Ok(()),
            Err(UnbufErr::Fallback) => {
                // Virtual/network filesystem rejected FILE_FLAG_NO_BUFFERING; fall through.
            }
            Err(UnbufErr::Op(e)) => return Err(e),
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
    let mut written: u64 = 0;
    let result = (|| -> Result<(), OpError> {
        loop {
            check_cancel(cancel)?;
            let n = io_err(src, input.read(buf))?;
            if n == 0 {
                break;
            }
            io_err(dest, output.write_all(&buf[..n]))?;
            written += n as u64;
            prog.bytes_done += n as u64;
            let now = Instant::now();
            if last_emit.is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL) {
                on_progress(prog);
                last_emit = Some(now);
            }
        }
        check_cancel(cancel)?;
        if written != len {
            let _ = output.set_len(written);
        }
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
        let mut written: u64 = 0;
        let write_res = (|| -> Result<(), OpError> {
            while let Ok(item) = filled_rx.recv() {
                check_cancel(cancel)?;
                let (buf, n) = match item {
                    Ok(pair) => pair,
                    Err(e) => return io_err(src, Err(e)),
                };
                io_err(dest, output.write_all(&buf[..n]))?;
                written += n as u64;
                prog.bytes_done += n as u64;
                let now = Instant::now();
                if last_emit.is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL) {
                    on_progress(prog);
                    last_emit = Some(now);
                }
                let _ = free_tx.send(buf);
            }
            check_cancel(cancel)?;
            if written != len {
                let _ = output.set_len(written);
            }
            io_err(dest, output.flush())
        })();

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
enum UnbufErr {
    Fallback,
    Op(OpError),
}

/// 4 KiB-aligned heap buffer for Windows `FILE_FLAG_NO_BUFFERING` I/O.
#[cfg(windows)]
struct AlignedBuf {
    ptr: *mut u8,
    len: usize,
    layout: std::alloc::Layout,
}

#[cfg(windows)]
// SAFETY: `AlignedBuf` exclusively owns its heap allocation, just like `Box<[u8]>`.
unsafe impl Send for AlignedBuf {}

#[cfg(windows)]
impl AlignedBuf {
    const ALIGN: usize = 4096;

    fn new(len: usize) -> Self {
        debug_assert!(len > 0 && len.is_multiple_of(Self::ALIGN));
        let layout = std::alloc::Layout::from_size_align(len, Self::ALIGN).expect("valid layout");
        // SAFETY: `layout` has non-zero size and power-of-two alignment.
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
        if ptr.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        Self { ptr, len, layout }
    }

    fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` is valid for `len` initialized bytes for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `ptr` is uniquely owned and valid for `len` bytes.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

#[cfg(windows)]
impl Drop for AlignedBuf {
    fn drop(&mut self) {
        // SAFETY: `ptr` was allocated with `self.layout` in `AlignedBuf::new`.
        unsafe { std::alloc::dealloc(self.ptr, self.layout) };
    }
}

/// Windows unbuffered 2-thread pipelined copier (`FILE_FLAG_NO_BUFFERING` + 4 KiB-aligned ring
/// buffer). Eliminates Windows Cache Manager flush stalls while preserving real-time progress
/// and instant cancellation.
#[cfg(windows)]
fn copy_file_pipelined_unbuffered(
    src: &Path,
    dest: &Path,
    meta: &fs::Metadata,
    cancel: &AtomicBool,
    prog: &mut Progress,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<(), UnbufErr> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
    const SECTOR: usize = AlignedBuf::ALIGN;

    let mut input = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(src)
        .map_err(|_| UnbufErr::Fallback)?;

    let mut output = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(dest)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(UnbufErr::Op(OpError::Io {
                path: dest.to_path_buf(),
                source: e,
            }));
        }
        Err(_) => return Err(UnbufErr::Fallback),
    };

    let base_bytes = prog.bytes_done;
    let mut exact_written: u64 = 0;
    let mut padded_written: u64 = 0;

    let result: Result<(), OpError> = std::thread::scope(|scope| {
        let (free_tx, free_rx) = mpsc::channel::<AlignedBuf>();
        let (filled_tx, filled_rx) = mpsc::channel::<Result<(AlignedBuf, usize), io::Error>>();

        for _ in 0..PIPELINE_BUFFERS {
            let _ = free_tx.send(AlignedBuf::new(PIPELINE_CHUNK_SIZE));
        }

        scope.spawn(move || {
            while let Ok(mut buf) = free_rx.recv() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let slice = buf.as_mut_slice();
                let mut total = 0;
                while total < slice.len() {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    match input.read(&mut slice[total..]) {
                        Ok(0) => break,
                        Ok(n) => {
                            total += n;
                            // With FILE_FLAG_NO_BUFFERING, a non-sector-aligned read only happens
                            // at EOF; stop immediately rather than issuing an unaligned read.
                            if !n.is_multiple_of(SECTOR) {
                                break;
                            }
                        }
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
                let (mut buf, n) = match item {
                    Ok(pair) => pair,
                    Err(e) => return io_err(src, Err(e)),
                };
                let padded = (n + SECTOR - 1) & !(SECTOR - 1);
                if padded > n {
                    buf.as_mut_slice()[n..padded].fill(0);
                }
                io_err(dest, output.write_all(&buf.as_slice()[..padded]))?;
                exact_written += n as u64;
                padded_written += padded as u64;
                prog.bytes_done = base_bytes + exact_written;
                let now = Instant::now();
                if last_emit.is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL) {
                    on_progress(prog);
                    last_emit = Some(now);
                }
                let _ = free_tx.send(buf);
            }
            check_cancel(cancel)?;
            Ok(())
        })();

        drop(free_tx);
        drop(filled_rx);
        write_res
    });

    if let Err(e) = result {
        drop(output);
        let _ = fs::remove_file(dest);
        return Err(UnbufErr::Op(e));
    }

    // Close the unbuffered handle before truncating to the exact byte length (if padded)
    // and restoring the modified timestamp.
    drop(output);

    if padded_written != exact_written {
        let f = fs::OpenOptions::new()
            .write(true)
            .open(dest)
            .map_err(|source| {
                let _ = fs::remove_file(dest);
                UnbufErr::Op(OpError::Io {
                    path: dest.to_path_buf(),
                    source,
                })
            })?;
        if let Err(source) = f.set_len(exact_written) {
            drop(f);
            let _ = fs::remove_file(dest);
            return Err(UnbufErr::Op(OpError::Io {
                path: dest.to_path_buf(),
                source,
            }));
        }
        if let Ok(t) = meta.modified() {
            let _ = f.set_modified(t);
        }
    } else if let Ok(t) = meta.modified()
        && let Ok(f) = fs::OpenOptions::new().write(true).open(dest)
    {
        let _ = f.set_modified(t);
    }

    let _ = fs::set_permissions(dest, meta.permissions());
    on_progress(prog);
    Ok(())
}
