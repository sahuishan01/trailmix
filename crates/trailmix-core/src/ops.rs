//! File operations: copy, move, rename, create folder and trash, each returning the steps that
//! undo it. Everything here is synchronous and UI-free: the app runs it on a worker thread and
//! uses the callbacks for progress, cancellation and conflict questions.
//!
//! Safety rules: nothing is ever overwritten silently (a replaced item goes to the trash first,
//! and that is recorded so undo can bring it back), a folder cannot be copied or moved into
//! itself, names are validated for every platform, and a cross-device move deletes the source
//! only after the copy has fully succeeded.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Where deleted things go. The real implementation uses the OS trash (`trailmix-trash`).
pub trait TrashBackend {
    fn trash(&self, path: &Path) -> io::Result<()>;
    /// Brings the most recently trashed item that was at `original` back to `original`.
    fn restore(&self, original: &Path) -> io::Result<()>;
    /// Restores several paths in one pass (OS backends override this to list the trash once).
    fn restore_many(&self, originals: &[&Path]) -> io::Result<()> {
        for &p in originals {
            self.restore(p)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Trash the existing item and put the new one in its place.
    Replace,
    Skip,
    /// Keep both by giving the new item a free name (`name (2).ext`).
    KeepBoth,
    /// Folder onto folder only: put the contents of the new one into the existing one, asking
    /// again for each name that clashes inside.
    Merge,
    Cancel,
}

pub struct Conflict<'a> {
    pub src: &'a Path,
    pub existing: &'a Path,
    /// Both are folders, so `Resolution::Merge` is possible.
    pub dirs: bool,
}

/// Where one item lands.
enum Dest {
    Skip,
    Path(PathBuf),
    /// Into this existing folder, item by item.
    Merge(PathBuf),
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current: PathBuf,
}

/// What an operation needs from its caller.
pub struct Ctl<'a> {
    pub cancel: &'a AtomicBool,
    pub trash: &'a dyn TrashBackend,
    pub progress: &'a mut dyn FnMut(&Progress),
    pub resolve: &'a mut dyn FnMut(&Conflict) -> Resolution,
}

#[derive(Debug)]
pub enum OpError {
    Cancelled,
    Invalid(String),
    Io { path: PathBuf, source: io::Error },
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpError::Cancelled => write!(f, "cancelled"),
            OpError::Invalid(m) => write!(f, "{m}"),
            OpError::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}
impl std::error::Error for OpError {}

fn io_err<T>(path: &Path, r: io::Result<T>) -> Result<T, OpError> {
    r.map_err(|source| OpError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// One reversible step. A user action may record several.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    /// Move `from` back to `to` (undoes a rename or a move).
    MoveBack { from: PathBuf, to: PathBuf },
    /// Remove something the operation created (undoes a copy or a new folder); goes to the trash.
    RemoveCreated(PathBuf),
    /// Restore a trashed item to where it was (undoes a delete, or a replace).
    RestoreTrashed(PathBuf),
    /// Undo a bulk rename: each `(from, to)` goes back, all together (so swaps work).
    RenameBack(Vec<(PathBuf, PathBuf)>),
}

pub type Undos = Vec<Undo>;

// ---------------------------------------------------------------- names

/// Why a file name is not acceptable on every platform Trailmix supports.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("The name cannot be empty".into());
    }
    if name == "." || name == ".." {
        return Err("That name is reserved".into());
    }
    if let Some(c) = name.chars().find(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
    }) {
        return Err(format!("The name cannot contain `{c}`"));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("The name cannot end with a dot or a space".into());
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        return Err(format!("`{stem}` is a reserved name on Windows"));
    }
    Ok(())
}

/// `dir/name`, or `dir/stem (2).ext`, `(3)`, … when taken.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .expect("an unused name exists")
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn name_of(p: &Path) -> Result<&std::ffi::OsStr, OpError> {
    p.file_name()
        .ok_or_else(|| OpError::Invalid(format!("{} has no file name", p.display())))
}

// ---------------------------------------------------------------- simple operations

pub fn rename(path: &Path, new_name: &str) -> Result<Undo, OpError> {
    validate_name(new_name).map_err(OpError::Invalid)?;
    let parent = path
        .parent()
        .ok_or_else(|| OpError::Invalid("cannot rename a root".into()))?;
    let target = parent.join(new_name);
    if target == path {
        return Err(OpError::Invalid("That is already the name".into()));
    }
    // On a case-insensitive filesystem `a.txt` -> `A.txt` "exists"; allow it only when it is
    // the exact same directory entry (without following leaf symlinks).
    let case_only = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_lowercase() == new_name.to_lowercase());
    if exists(&target) && !(case_only && same_entry(path, &target)) {
        return Err(OpError::Invalid(format!("`{new_name}` already exists")));
    }
    io_err(path, fs::rename(path, &target))?;
    Ok(Undo::MoveBack {
        from: target,
        to: path.to_path_buf(),
    })
}

/// True when `a` and `b` refer to the exact same directory entry without following leaf symlinks.
fn same_entry(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let (Some(pa), Some(pb)) = (a.parent(), b.parent()) else {
            return false;
        };
        let (Some(na), Some(nb)) = (a.file_name(), b.file_name()) else {
            return false;
        };
        let (Ok(ca), Ok(cb)) = (fs::canonicalize(pa), fs::canonicalize(pb)) else {
            return false;
        };
        ca == cb
            && na.to_string_lossy().to_lowercase() == nb.to_string_lossy().to_lowercase()
            && fs::symlink_metadata(a).is_ok()
            && fs::symlink_metadata(b).is_ok()
    }
}

/// Creates a folder with a free name based on `base` (for example "New folder").
pub fn create_dir(parent: &Path, base: &str) -> Result<(PathBuf, Undo), OpError> {
    validate_name(base).map_err(OpError::Invalid)?;
    let p = unique_path(parent, base);
    io_err(&p, fs::create_dir(&p))?;
    Ok((p.clone(), Undo::RemoveCreated(p)))
}

/// Creates an empty file named `base` (or `base (2)` etc. when taken). Never overwrites.
pub fn create_file(parent: &Path, base: &str) -> Result<(PathBuf, Undo), OpError> {
    validate_name(base).map_err(OpError::Invalid)?;
    let p = unique_path(parent, base);
    let made = fs::OpenOptions::new().write(true).create_new(true).open(&p);
    io_err(&p, made.map(|_| ()))?;
    Ok((p.clone(), Undo::RemoveCreated(p)))
}

pub fn trash_all(
    paths: &[PathBuf],
    backend: &dyn TrashBackend,
    cancel: &AtomicBool,
) -> Result<Undos, (Undos, OpError)> {
    let mut done = Undos::new();
    for p in paths {
        if cancel.load(Ordering::Relaxed) {
            return Err((done, OpError::Cancelled));
        }
        if let Err(e) = backend.trash(p) {
            return Err((
                done,
                OpError::Io {
                    path: p.clone(),
                    source: e,
                },
            ));
        }
        done.push(Undo::RestoreTrashed(p.clone()));
    }
    Ok(done)
}

pub fn undo(step: &Undo, backend: &dyn TrashBackend) -> Result<(), OpError> {
    match step {
        Undo::MoveBack { from, to } => {
            if exists(to) {
                return Err(OpError::Invalid(format!(
                    "{} already exists, so the change cannot be undone",
                    to.display()
                )));
            }
            // A merge-move may have removed the (then empty) source folder: bring it back.
            if let Some(parent) = to.parent() {
                io_err(parent, fs::create_dir_all(parent))?;
            }
            move_path(from, to, None, &AtomicBool::new(false), &mut |_| {})
        }
        Undo::RenameBack(pairs) => {
            let back: Vec<(PathBuf, String)> = pairs
                .iter()
                .filter_map(|(from, to)| {
                    Some((from.clone(), to.file_name()?.to_string_lossy().into_owned()))
                })
                .collect();
            crate::bulk::rename_many(&back).map(|_| ())
        }
        Undo::RemoveCreated(p) => io_err(p, backend.trash(p)),
        Undo::RestoreTrashed(p) => {
            if exists(p) {
                return Err(OpError::Invalid(format!(
                    "{} already exists, so it cannot be restored",
                    p.display()
                )));
            }
            io_err(p, backend.restore(p))
        }
    }
}

/// Undoes `steps` (as recorded, oldest first) in reverse order, stopping at the first failure.
///
/// A replaced file and the copy that replaced it share a path, and an OS trash restores the
/// newest item at a path. So when a created item must be removed and an older one restored at
/// the same path, the created item is first moved aside, then the old one is restored, then the
/// aside item goes to the trash: otherwise the restore would bring back the copy.
pub fn undo_steps(
    steps: &[Undo],
    backend: &dyn TrashBackend,
    cancel: &AtomicBool,
) -> Result<(), (Undos, OpError)> {
    let mut i = steps.len();
    while i > 0 {
        i -= 1;
        let completed = || steps[i + 1..].to_vec();
        if cancel.load(Ordering::Relaxed) {
            return Err((completed(), OpError::Cancelled));
        }
        if let (Undo::RemoveCreated(p), Some(Undo::RestoreTrashed(q))) =
            (&steps[i], i.checked_sub(1).map(|j| &steps[j]))
            && p == q
        {
            let Some(parent) = p.parent() else {
                return Err((
                    completed(),
                    OpError::Invalid("cannot undo at a root".into()),
                ));
            };
            let aside = unique_path(parent, ".trailmix-undo");
            if let Err(e) = io_err(p, fs::rename(p, &aside)) {
                return Err((completed(), e));
            }
            if let Err(e) = backend.restore(p) {
                // Put the newer file back so it is not left hidden as `.trailmix-undo`.
                let _ = fs::rename(&aside, p);
                return Err((
                    completed(),
                    OpError::Io {
                        path: p.clone(),
                        source: e,
                    },
                ));
            }
            if let Err(e) = io_err(&aside, backend.trash(&aside)) {
                return Err((completed(), e));
            }
            i -= 1;
            continue;
        }
        if matches!(&steps[i], Undo::RestoreTrashed(_)) {
            // Batch consecutive pure `RestoreTrashed` steps so OS trash backends list the
            // Recycle Bin only once for multi-file undo (avoiding O(N*M) scans).
            let mut batch_start = i;
            while batch_start > 0 && matches!(&steps[batch_start - 1], Undo::RestoreTrashed(_)) {
                batch_start -= 1;
            }
            if batch_start < i {
                let mut paths: Vec<&Path> = Vec::with_capacity(i - batch_start + 1);
                for step in steps[batch_start..=i].iter().rev() {
                    if let Undo::RestoreTrashed(p) = step {
                        if exists(p) {
                            return Err((
                                completed(),
                                OpError::Invalid(format!(
                                    "{} already exists, so it cannot be restored",
                                    p.display()
                                )),
                            ));
                        }
                        paths.push(p.as_path());
                    }
                }
                if let Err(source) = backend.restore_many(&paths) {
                    return Err((
                        completed(),
                        OpError::Io {
                            path: paths[0].to_path_buf(),
                            source,
                        },
                    ));
                }
                i = batch_start;
                continue;
            }
        }
        if let Err(e) = undo(&steps[i], backend) {
            return Err((completed(), e));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- copy and move

pub fn total_bytes(p: &Path) -> u64 {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| total_bytes(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

fn check_not_into_self(src: &Path, dest_dir: &Path) -> Result<(), OpError> {
    let (Ok(s), Ok(d)) = (fs::canonicalize(src), fs::canonicalize(dest_dir)) else {
        return Ok(());
    };
    if fs::symlink_metadata(src)
        .map(|m| m.is_dir())
        .unwrap_or(false)
        && d.starts_with(&s)
    {
        return Err(OpError::Invalid(format!(
            "Cannot put `{}` inside itself",
            src.display()
        )));
    }
    Ok(())
}

struct Run<'a, 'b> {
    ctl: &'a mut Ctl<'b>,
    undos: Undos,
    prog: Progress,
    small_buf: Vec<u8>,
}

impl Run<'_, '_> {
    fn check_cancel(&self) -> Result<(), OpError> {
        if self.ctl.cancel.load(Ordering::Relaxed) {
            Err(OpError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Decides where `src` lands in `dest_dir`.
    fn destination(&mut self, src: &Path, dest_dir: &Path, moving: bool) -> Result<Dest, OpError> {
        // Keep exact `OsStr` bytes so non-UTF-8 Unix filenames are never silently corrupted.
        let raw_name = name_of(src)?;
        let target = dest_dir.join(raw_name);
        if !exists(&target) {
            return Ok(Dest::Path(target));
        }
        let lossy_name = raw_name.to_string_lossy();
        // Pasting a copy next to the original is not a conflict: it makes "name (2)".
        if target == src || same_entry(&target, src) {
            return Ok(if moving {
                Dest::Skip
            } else {
                Dest::Path(unique_path(dest_dir, &lossy_name))
            });
        }
        let is_dir = |p: &Path| fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false);
        let dirs = is_dir(src) && is_dir(&target);
        match (self.ctl.resolve)(&Conflict {
            src,
            existing: &target,
            dirs,
        }) {
            Resolution::Cancel => Err(OpError::Cancelled),
            Resolution::Skip => Ok(Dest::Skip),
            Resolution::KeepBoth => Ok(Dest::Path(unique_path(dest_dir, &lossy_name))),
            Resolution::Merge if dirs => Ok(Dest::Merge(target)),
            // Merge makes no sense for files: treat a stray answer as the safe choice.
            Resolution::Merge => Ok(Dest::Skip),
            Resolution::Replace => {
                io_err(&target, self.ctl.trash.trash(&target))?;
                self.undos.push(Undo::RestoreTrashed(target.clone()));
                Ok(Dest::Path(target))
            }
        }
    }

    /// Copies or moves `src` into `dest_dir`, resolving a name clash as asked.
    fn put(
        &mut self,
        src: &Path,
        dest_dir: &Path,
        moving: bool,
        precomputed_bytes: Option<u64>,
    ) -> Result<(), OpError> {
        self.check_cancel()?;
        match self.destination(src, dest_dir, moving)? {
            Dest::Skip => {}
            Dest::Merge(target) => {
                let mut names: Vec<_> = io_err(src, fs::read_dir(src))?
                    .flatten()
                    .map(|e| e.file_name())
                    .collect();
                names.sort();
                for n in names {
                    self.put(&src.join(&n), &target, moving, None)?;
                }
                if moving {
                    // The emptied source folder goes away; leftovers (skipped items) keep it.
                    let _ = fs::remove_dir(src);
                }
            }
            Dest::Path(dest) => {
                if moving {
                    let cancel = self.ctl.cancel;
                    let progress = &mut *self.ctl.progress;
                    let prog = &mut self.prog;
                    prog.current = src.to_path_buf();
                    move_path(src, &dest, precomputed_bytes, cancel, &mut |delta| {
                        prog.bytes_done += delta;
                        progress(prog);
                    })?;
                    self.undos.push(Undo::MoveBack {
                        from: dest,
                        to: src.to_path_buf(),
                    });
                } else {
                    self.copy_tree(src, &dest).inspect_err(|_| {
                        // A cancelled or failed copy removes what it started, never the source.
                        let _ = remove_tree(&dest);
                    })?;
                    self.undos.push(Undo::RemoveCreated(dest));
                }
            }
        }
        Ok(())
    }

    fn copy_tree(&mut self, src: &Path, dest: &Path) -> Result<(), OpError> {
        self.check_cancel()?;
        let meta = io_err(src, fs::symlink_metadata(src))?;
        if meta.file_type().is_symlink() {
            copy_symlink(src, dest)?;
        } else if meta.is_dir() {
            io_err(dest, fs::create_dir(dest))?;
            let mut names: Vec<_> = io_err(src, fs::read_dir(src))?
                .flatten()
                .map(|e| e.file_name())
                .collect();
            names.sort();
            for n in names {
                self.copy_tree(&src.join(&n), &dest.join(&n))?;
            }
            // Best effort: a folder's permissions should not make a finished copy fail.
            let _ = fs::set_permissions(dest, meta.permissions());
        } else {
            self.copy_file(src, dest, &meta)?;
        }
        Ok(())
    }

    fn copy_file(&mut self, src: &Path, dest: &Path, meta: &fs::Metadata) -> Result<(), OpError> {
        crate::copy::copy_file(
            src,
            dest,
            meta,
            &mut self.small_buf,
            self.ctl.cancel,
            &mut self.prog,
            self.ctl.progress,
        )
    }
}

#[cfg(unix)]
fn copy_symlink(src: &Path, dest: &Path) -> Result<(), OpError> {
    let target = io_err(src, fs::read_link(src))?;
    io_err(dest, std::os::unix::fs::symlink(target, dest))
}

#[cfg(windows)]
fn copy_symlink(src: &Path, dest: &Path) -> Result<(), OpError> {
    let target = io_err(src, fs::read_link(src))?;
    let is_dir = fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
    io_err(
        dest,
        if is_dir {
            std::os::windows::fs::symlink_dir(&target, dest)
        } else {
            std::os::windows::fs::symlink_file(&target, dest)
        },
    )
}

pub fn copy_into(
    srcs: &[PathBuf],
    dest_dir: &Path,
    ctl: &mut Ctl,
) -> Result<Undos, (Undos, OpError)> {
    transfer(srcs, dest_dir, ctl, false)
}

pub fn move_into(
    srcs: &[PathBuf],
    dest_dir: &Path,
    ctl: &mut Ctl,
) -> Result<Undos, (Undos, OpError)> {
    transfer(srcs, dest_dir, ctl, true)
}

/// On failure the steps already completed come back too, so the caller can still offer undo.
fn transfer(
    srcs: &[PathBuf],
    dest_dir: &Path,
    ctl: &mut Ctl,
    moving: bool,
) -> Result<Undos, (Undos, OpError)> {
    let sizes: Vec<u64> = srcs.iter().map(|s| total_bytes(s)).collect();
    let total: u64 = sizes.iter().sum();
    let mut run = Run {
        ctl,
        undos: Vec::new(),
        prog: Progress {
            bytes_total: total,
            ..Default::default()
        },
        small_buf: Vec::new(),
    };
    let result = (|| -> Result<(), OpError> {
        for (src, size) in srcs.iter().zip(sizes) {
            run.check_cancel()?;
            check_not_into_self(src, dest_dir)?;
            run.put(src, dest_dir, moving, Some(size))?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(run.undos),
        Err(e) => Err((run.undos, e)),
    }
}

fn remove_tree(p: &Path) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => {
            if let Err(e) = fs::remove_dir_all(p) {
                #[cfg(windows)]
                if e.kind() == io::ErrorKind::PermissionDenied {
                    clear_readonly_tree(p);
                    return fs::remove_dir_all(p);
                }
                return Err(e);
            }
            Ok(())
        }
        Ok(_) => {
            if let Err(e) = fs::remove_file(p) {
                #[cfg(windows)]
                if e.kind() == io::ErrorKind::PermissionDenied {
                    clear_readonly(p);
                    return fs::remove_file(p);
                }
                return Err(e);
            }
            Ok(())
        }
        Err(_) => Ok(()),
    }
}

#[cfg(windows)]
fn clear_readonly(p: &Path) {
    if let Ok(m) = fs::symlink_metadata(p) {
        let mut perms = m.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(p, perms);
        }
    }
}

#[cfg(windows)]
fn clear_readonly_tree(p: &Path) {
    clear_readonly(p);
    if let Ok(rd) = fs::read_dir(p) {
        for entry in rd.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                clear_readonly_tree(&path);
            } else {
                clear_readonly(&path);
            }
        }
    }
}

/// Moves `src` to exactly `dest` (which must not exist). Renames when it can; across devices
/// it copies and deletes the source only after the copy fully succeeded. `bytes` is told how
/// many bytes a cross-device copy moved.
fn move_path(
    src: &Path,
    dest: &Path,
    known_bytes: Option<u64>,
    cancel: &AtomicBool,
    bytes: &mut dyn FnMut(u64),
) -> Result<(), OpError> {
    match fs::rename(src, dest) {
        Ok(()) => {
            bytes(known_bytes.unwrap_or_else(|| total_bytes(dest)));
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            struct NoTrash;
            impl TrashBackend for NoTrash {
                fn trash(&self, _: &Path) -> io::Result<()> {
                    Err(io::Error::other("no trash in a cross-device move"))
                }
                fn restore(&self, _: &Path) -> io::Result<()> {
                    Err(io::Error::other("no trash in a cross-device move"))
                }
            }
            let mut last = 0u64;
            let mut sink = |p: &Progress| {
                let delta = p.bytes_done.saturating_sub(last);
                last = p.bytes_done;
                if delta > 0 {
                    bytes(delta);
                }
            };
            let mut deny = |_: &Conflict| Resolution::Cancel;
            let mut ctl = Ctl {
                cancel,
                trash: &NoTrash,
                progress: &mut sink,
                resolve: &mut deny,
            };
            let mut run = Run {
                ctl: &mut ctl,
                undos: vec![],
                prog: Progress::default(),
                small_buf: Vec::new(),
            };
            run.copy_tree(src, dest).inspect_err(|_| {
                let _ = remove_tree(dest);
            })?;
            io_err(src, remove_tree(src))
        }
        Err(e) => io_err(src, Err(e)),
    }
}
