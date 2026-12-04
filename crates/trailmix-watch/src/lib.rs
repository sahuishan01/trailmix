//! Live directory watching: tells the app that a folder it is showing has changed.
//!
//! Design: watch each open folder non-recursively with the OS facility (inotify, FSEvents,
//! ReadDirectoryChangesW) through `notify`; reduce every event to "folder X changed"; and
//! debounce, so a burst of 500 writes becomes one refresh. The watcher only says *which folder*
//! changed. The app re-lists it, which keeps one code path for showing a folder.

mod debounce;

pub use debounce::Debouncer;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Quiet time after the last event before a folder is reported.
pub const QUIET: Duration = Duration::from_millis(150);
/// A folder that never goes quiet (a download in progress) is still reported this often.
pub const MAX_WAIT: Duration = Duration::from_secs(1);

pub struct DirWatcher {
    watcher: RecommendedWatcher,
    watched: Arc<Mutex<HashSet<PathBuf>>>,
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

impl DirWatcher {
    /// `on_change` runs on a background thread, once per changed folder per burst.
    pub fn new(on_change: impl Fn(PathBuf) + Send + 'static) -> notify::Result<DirWatcher> {
        let watched: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let (tx, rx) = channel::<PathBuf>();

        let seen = watched.clone();
        let send: Sender<PathBuf> = tx;
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(ev) = res else { return };
            // Reading or opening a folder is an "access" event on some platforms; reacting to
            // it would make every refresh trigger the next one.
            if matches!(ev.kind, EventKind::Access(_) | EventKind::Other) {
                return;
            }
            let set = seen.lock().unwrap();
            let folders: HashSet<PathBuf> =
                ev.paths.iter().filter_map(|p| folder_of(p, &set)).collect();
            drop(set);
            for f in folders {
                let _ = send.send(f);
            }
        })?;

        std::thread::Builder::new()
            .name("trailmix-watch-debounce".into())
            .spawn(move || {
                let mut deb = Debouncer::new(QUIET, MAX_WAIT);
                loop {
                    let got = match deb.next_deadline() {
                        Some(deadline) => {
                            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        }
                        None => rx
                            .recv()
                            .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
                    };
                    match got {
                        Ok(dir) => deb.push(dir, Instant::now()),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    for dir in deb.due(Instant::now()) {
                        on_change(dir);
                    }
                }
            })
            .map_err(notify::Error::io)?;

        Ok(DirWatcher { watcher, watched })
    }

    /// Makes the watched set exactly `dirs`. Returns the folders that could not be watched
    /// (deleted, no permission, OS watch limit): those still work, they just don't live-update.
    pub fn set_dirs(&mut self, dirs: &HashSet<PathBuf>) -> Vec<(PathBuf, notify::Error)> {
        let mut failed = Vec::new();
        let current = self.watched.lock().unwrap().clone();
        for gone in current.difference(dirs) {
            let _ = self.watcher.unwatch(gone);
            self.watched.lock().unwrap().remove(gone);
        }
        for new in dirs.difference(&current) {
            // Register before watching so no event can arrive for a folder we do not know yet.
            self.watched.lock().unwrap().insert(new.clone());
            if let Err(e) = self.watcher.watch(new, RecursiveMode::NonRecursive) {
                self.watched.lock().unwrap().remove(new);
                failed.push((new.clone(), e));
            }
        }
        failed
    }
}
