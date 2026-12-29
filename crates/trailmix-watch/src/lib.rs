//! Live directory watching: tells the app that a folder it is showing has changed.
//!
//! Design: watch each open folder non-recursively with the OS facility (inotify, FSEvents,
//! ReadDirectoryChangesW) through `notify`; reduce every event to "folder X changed"; and
//! debounce, so a burst of 500 writes becomes one refresh. The watcher only says *which folder*
//! changed. The app re-lists it, which keeps one code path for showing a folder.

mod debounce;

pub use debounce::Debouncer;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Quiet time after the last event before a folder is reported.
pub const QUIET: Duration = Duration::from_millis(150);
/// A folder that never goes quiet (a download in progress) is still reported this often.
pub const MAX_WAIT: Duration = Duration::from_secs(1);

/// What happened to a watched file or folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Created,
    Modified,
    Removed,
    Renamed,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Created => "Created",
            ChangeKind::Modified => "Modified",
            ChangeKind::Removed => "Removed",
            ChangeKind::Renamed => "Renamed",
        }
    }
}

/// A non-system, non-noisy file-system change event reported to the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEvent {
    pub kind: ChangeKind,
    pub path: PathBuf,
}

pub struct DirWatcher {
    watcher: RecommendedWatcher,
    watched: Arc<Mutex<HashSet<PathBuf>>>,
    recursive: Arc<Mutex<HashSet<PathBuf>>>,
    /// Parents watched only to hear when a watched folder itself is deleted or renamed:
    /// Windows reports that to the parent, not to the folder.
    parents: HashSet<PathBuf>,
}

fn has_segment(path: &Path, targets: &[&str]) -> bool {
    let raw = path.to_string_lossy();
    raw.split(['/', '\\'])
        .any(|seg| targets.contains(&seg.to_ascii_lowercase().as_str()))
}

/// Checks only the top-level directory segment right under the drive/volume root so OS folders
/// like `C:\Windows` or `C:\Recovery` are filtered without hiding `Documents\Windows`.
fn root_segment_is(path: &Path, targets: &[&str]) -> bool {
    let raw = path.to_string_lossy();
    let trimmed = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
        .unwrap_or(&raw);
    let mut segs = trimmed.split(['/', '\\']).filter(|s| !s.is_empty());
    let Some(first) = segs.next() else {
        return false;
    };
    let candidate = if first.len() == 2
        && first.as_bytes()[0].is_ascii_alphabetic()
        && first.as_bytes()[1] == b':'
    {
        match segs.next() {
            Some(s) => s,
            None => return false,
        }
    } else {
        first
    };
    targets.contains(&candidate.to_ascii_lowercase().as_str())
}

fn file_name_lower(path: &Path) -> Option<String> {
    path.to_string_lossy()
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
}

/// Returns `true` for OS/system paths whose background writes should not trigger refreshes or
/// file-modification notifications (Windows system folders, paging/hive files, shell metadata).
pub fn is_system_path(path: &Path) -> bool {
    const SYS_DIRS: &[&str] = &[
        "windows",
        "$recycle.bin",
        "system volume information",
        "$extend",
        "recovery",
        "config.msi",
        "perflogs",
    ];
    if root_segment_is(path, SYS_DIRS) {
        return true;
    }
    if let Some(lower) = file_name_lower(path)
        && (matches!(
            lower.as_str(),
            "pagefile.sys" | "hiberfil.sys" | "swapfile.sys" | "desktop.ini" | "thumbs.db"
        ) || lower.starts_with("dumpstack.log")
            || lower.starts_with("ntuser.dat")
            || lower.starts_with("usrclass.dat"))
    {
        return true;
    }
    false
}

/// Stricter filter for user-facing file-change notifications: excludes system paths plus
/// high-churn caches, build directories, and temporary/partial write files.
pub fn is_noisy_path(path: &Path) -> bool {
    if is_system_path(path) {
        return true;
    }
    const NOISE_DIRS: &[&str] = &["node_modules", ".git", "target", "__pycache__", ".cache"];
    if has_segment(path, NOISE_DIRS) {
        return true;
    }
    if let Some(lower) = file_name_lower(path)
        && (lower.starts_with("~$")
            || lower.ends_with(".tmp")
            || lower.ends_with(".part")
            || lower.ends_with(".crdownload")
            || lower.ends_with(".swp"))
    {
        return true;
    }
    false
}

fn change_kind_of(kind: &EventKind) -> Option<ChangeKind> {
    match kind {
        EventKind::Create(_) => Some(ChangeKind::Created),
        EventKind::Modify(notify::event::ModifyKind::Name(_)) => Some(ChangeKind::Renamed),
        EventKind::Modify(_) => Some(ChangeKind::Modified),
        EventKind::Remove(_) => Some(ChangeKind::Removed),
        EventKind::Any => Some(ChangeKind::Modified),
        EventKind::Access(_) | EventKind::Other => None,
    }
}

/// The folder an event is about: the folder itself (it was removed or renamed) or the one that
/// contains the changed item. `None` for folders nobody asked about.
fn folder_of(path: &Path, watched: &HashSet<PathBuf>) -> Option<PathBuf> {
    if watched.contains(path) {
        return Some(path.to_path_buf());
    }
    path.parent()
        .filter(|p| watched.contains(*p))
        .map(Path::to_path_buf)
}

enum WatchMsg {
    Dir(PathBuf),
    File(FileEvent),
}

const MAX_EVENTS_PER_FLUSH: usize = 128;

impl DirWatcher {
    /// `on_change` runs on a background thread, once per changed folder per burst.
    pub fn new(on_change: impl Fn(PathBuf) + Send + 'static) -> notify::Result<DirWatcher> {
        Self::with_events(on_change, |_| {})
    }

    /// Like [`DirWatcher::new`], also invoking `on_event` for non-system, non-noisy file changes.
    pub fn with_events(
        on_change: impl Fn(PathBuf) + Send + 'static,
        on_event: impl Fn(FileEvent) + Send + Sync + 'static,
    ) -> notify::Result<DirWatcher> {
        let watched: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let recursive: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let (tx, rx) = channel::<WatchMsg>();

        let seen = watched.clone();
        let seen_rec = recursive.clone();
        let send: Sender<WatchMsg> = tx;
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(ev) = res else { return };
            // Reading or opening a folder is an "access" event on some platforms; reacting to
            // it would make every refresh trigger the next one.
            let Some(ck) = change_kind_of(&ev.kind) else {
                return;
            };
            let set = seen.lock().unwrap();
            let rec = seen_rec.lock().unwrap();
            let folders: HashSet<PathBuf> = ev
                .paths
                .iter()
                .filter(|p| !is_system_path(p))
                .filter_map(|p| folder_of(p, &set))
                .collect();
            // Only forward file events that belong to an explicitly watched or recursive folder,
            // never sibling changes coming from `parents`-only watches.
            let mut file_events: Vec<FileEvent> = Vec::new();
            let mut emitted: HashSet<PathBuf> = HashSet::new();
            for p in &ev.paths {
                let tracked = folder_of(p, &set).is_some() || rec.iter().any(|r| p.starts_with(r));
                if tracked && !is_noisy_path(p) && emitted.insert(p.clone()) {
                    file_events.push(FileEvent {
                        kind: ck,
                        path: p.clone(),
                    });
                }
            }
            drop(rec);
            drop(set);
            for f in folders {
                let _ = send.send(WatchMsg::Dir(f));
            }
            for fe in file_events {
                let _ = send.send(WatchMsg::File(fe));
            }
        })?;

        std::thread::Builder::new()
            .name("trailmix-watch-debounce".into())
            .spawn(move || {
                let mut deb = Debouncer::new(QUIET, MAX_WAIT);
                let mut pending_events: HashMap<PathBuf, ChangeKind> = HashMap::new();
                let mut ev_first: Option<Instant> = None;
                let mut ev_last: Option<Instant> = None;
                loop {
                    let ev_deadline = ev_last.and_then(|last| {
                        let q = last + QUIET;
                        ev_first.map(|first| q.min(first + MAX_WAIT))
                    });
                    let next_dl = match (deb.next_deadline(), ev_deadline) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    let got = match next_dl {
                        Some(deadline) => {
                            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        }
                        None => rx
                            .recv()
                            .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
                    };
                    let now = Instant::now();
                    match got {
                        Ok(WatchMsg::Dir(dir)) => deb.push(dir, now),
                        Ok(WatchMsg::File(fe)) => {
                            if pending_events.len() < MAX_EVENTS_PER_FLUSH
                                || pending_events.contains_key(&fe.path)
                            {
                                pending_events.insert(fe.path, fe.kind);
                            }
                            ev_first.get_or_insert(now);
                            ev_last = Some(now);
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    for dir in deb.due(now) {
                        on_change(dir);
                    }
                    let flush_ev = ev_last.is_some_and(|last| now.duration_since(last) >= QUIET)
                        || ev_first.is_some_and(|first| now.duration_since(first) >= MAX_WAIT);
                    if flush_ev && !pending_events.is_empty() {
                        for (path, kind) in pending_events.drain() {
                            on_event(FileEvent { kind, path });
                        }
                        ev_first = None;
                        ev_last = None;
                    }
                }
            })
            .map_err(notify::Error::io)?;

        Ok(DirWatcher {
            watcher,
            watched,
            recursive,
            parents: HashSet::new(),
        })
    }

    /// Makes the watched set exactly `dirs`. Returns the folders that could not be watched
    /// (deleted, no permission, OS watch limit): those still work, they just don't live-update.
    pub fn set_dirs(&mut self, dirs: &HashSet<PathBuf>) -> Vec<(PathBuf, notify::Error)> {
        let mut failed = Vec::new();
        let current = self.watched.lock().unwrap().clone();
        let rec = self.recursive.lock().unwrap().clone();
        for gone in current.difference(dirs) {
            if !rec.contains(gone) {
                let _ = self.watcher.unwatch(gone);
            }
            self.watched.lock().unwrap().remove(gone);
        }
        for new in dirs.difference(&current) {
            // Register before watching so no event can arrive for a folder we do not know yet.
            self.watched.lock().unwrap().insert(new.clone());
            if !rec.contains(new)
                && let Err(e) = self.watcher.watch(new, RecursiveMode::NonRecursive)
            {
                self.watched.lock().unwrap().remove(new);
                failed.push((new.clone(), e));
            }
        }
        // The parents of watched folders, unless they are watched already.
        let want: HashSet<PathBuf> = dirs
            .iter()
            .filter_map(|d| d.parent().map(Path::to_path_buf))
            .filter(|p| !dirs.contains(p))
            .collect();
        for old in self.parents.difference(&want) {
            if !dirs.contains(old) && !rec.contains(old) {
                let _ = self.watcher.unwatch(old);
            }
        }
        for new in want.difference(&self.parents) {
            if !rec.contains(new) {
                // Best effort: without it a deleted folder is only noticed on the next refresh.
                let _ = self.watcher.watch(new, RecursiveMode::NonRecursive);
            }
        }
        self.parents = want;
        failed
    }

    /// Watches user-chosen folders recursively for file-change notifications.
    pub fn set_recursive_dirs(&mut self, dirs: &HashSet<PathBuf>) -> Vec<(PathBuf, notify::Error)> {
        let mut failed = Vec::new();
        let cur_rec = self.recursive.lock().unwrap().clone();
        let old: Vec<PathBuf> = cur_rec.difference(dirs).cloned().collect();
        for gone in old {
            self.recursive.lock().unwrap().remove(&gone);
            let _ = self.watcher.unwatch(&gone);
            if self.watched.lock().unwrap().contains(&gone) || self.parents.contains(&gone) {
                let _ = self.watcher.watch(&gone, RecursiveMode::NonRecursive);
            }
        }
        let add: Vec<PathBuf> = dirs.difference(&cur_rec).cloned().collect();
        for new in add {
            if !new.is_dir() {
                continue;
            }
            if let Err(e) = self.watcher.watch(&new, RecursiveMode::Recursive) {
                failed.push((new, e));
            } else {
                self.recursive.lock().unwrap().insert(new);
            }
        }
        failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn watcher_for(dir: &Path) -> (DirWatcher, std::sync::mpsc::Receiver<PathBuf>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let mut w = DirWatcher::new(move |p| {
            let _ = tx.lock().unwrap().send(p);
        })
        .unwrap();
        w.set_dirs(&HashSet::from([dir.to_path_buf()]));
        (w, rx)
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tm-watch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("open")).unwrap();
        // FSEvents reports real paths, and the temp dir is behind a symlink on macOS.
        if cfg!(target_os = "macos") {
            return std::fs::canonicalize(&d).unwrap();
        }
        d
    }

    #[test]
    fn deleting_the_watched_folder_itself_is_reported() {
        let root = scratch("del");
        let open = root.join("open");
        let (_w, rx) = watcher_for(&open);
        std::fs::remove_dir(&open).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(3)).expect("a report");
        assert_eq!(got, open);
    }

    #[test]
    fn a_sibling_change_beside_the_watched_folder_is_not_reported() {
        let root = scratch("sib");
        let open = root.join("open");
        let (_w, rx) = watcher_for(&open);
        std::fs::write(root.join("sibling.txt"), "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        std::fs::write(open.join("inside.txt"), "x").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), open);
    }

    #[test]
    fn moving_up_to_parent_keeps_watching_it() {
        let root = scratch("up-parent");
        let open = root.join("open");
        let (mut w, rx) = watcher_for(&open);
        w.set_dirs(&HashSet::from([root.clone()]));
        std::fs::write(root.join("new.txt"), "x").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), root);
    }

    #[test]
    fn filters_windows_system_paths_and_metadata() {
        assert!(is_system_path(Path::new(r"C:\Windows\System32\kernel.dll")));
        assert!(is_system_path(Path::new(r"C:\$Recycle.Bin\S-1-5\foo")));
        assert!(is_system_path(Path::new(
            r"D:\System Volume Information\wp.dat"
        )));
        assert!(is_system_path(Path::new(r"C:\pagefile.sys")));
        assert!(is_system_path(Path::new(r"C:\Users\me\NTUSER.DAT.LOG1")));
        assert!(is_system_path(Path::new(
            r"C:\Users\me\Desktop\desktop.ini"
        )));
        assert!(is_system_path(Path::new(r"C:\Photos\Thumbs.db")));
        assert!(!is_system_path(Path::new(
            r"C:\Users\me\Documents\note.txt"
        )));
        // User folders named `Windows` or `Recovery` below the volume root are NOT OS folders.
        assert!(!is_system_path(Path::new(
            r"C:\Users\me\Documents\Windows\notes.txt"
        )));
        assert!(!is_system_path(Path::new(
            "/home/me/Projects/recovery/a.rs"
        )));
        assert!(is_noisy_path(Path::new(
            r"C:\proj\node_modules\pkg\index.js"
        )));
        assert!(is_noisy_path(Path::new(r"C:\proj\target\debug\app.exe")));
        assert!(is_noisy_path(Path::new(r"C:\Users\me\file.crdownload")));
        assert!(is_noisy_path(Path::new(r"C:\Users\me\~$doc.docx")));
        assert!(!is_noisy_path(Path::new(r"C:\Users\me\Documents\note.txt")));
    }

    #[test]
    fn with_events_reports_non_noisy_file_changes() {
        let root = scratch("events");
        let open = root.join("open");
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let mut w = DirWatcher::with_events(
            |_| {},
            move |ev| {
                let _ = tx.lock().unwrap().send(ev);
            },
        )
        .unwrap();
        w.set_recursive_dirs(&HashSet::from([open.clone()]));
        let want = open.join("report.txt");
        std::fs::write(&want, "hi").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_file = false;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(ev) if ev.path == want => {
                    saw_file = true;
                    break;
                }
                Ok(_) => continue, // macOS FSEvents may report the directory creation first.
                Err(_) => break,
            }
        }
        assert!(saw_file, "expected file event for {}", want.display());
    }

    #[test]
    fn with_events_ignores_sibling_changes_in_parent_folder() {
        let root = scratch("parent-iso");
        let open = root.join("open");
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let mut w = DirWatcher::with_events(
            |_| {},
            move |ev| {
                let _ = tx.lock().unwrap().send(ev);
            },
        )
        .unwrap();
        w.set_dirs(&HashSet::from([open.clone()]));
        let sibling = root.join("unrelated.txt");
        std::fs::write(&sibling, "nope").unwrap();
        let leak = rx.recv_timeout(Duration::from_millis(500));
        assert!(
            leak.as_ref().is_err() || leak.as_ref().is_ok_and(|ev| ev.path != sibling),
            "unexpected parent-dir leak: {leak:?}"
        );
    }
}
