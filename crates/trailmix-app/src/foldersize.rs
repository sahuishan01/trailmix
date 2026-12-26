//! Optional folder sizes in the Size column. Folders in view are measured one at a time on a
//! worker (symlinks are not followed); results are remembered until something inside changes.
//! Leaving the folder cancels what is still being measured.

use crate::app::{App, Msg};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// How many folders of one listing are measured; a huge listing is not walked in full.
const MAX_PER_FOLDER: usize = 300;

#[derive(Default)]
pub struct Sizes {
    pub done: std::collections::HashMap<PathBuf, u64>,
    queue: std::collections::VecDeque<PathBuf>,
    queued: HashSet<PathBuf>,
    busy: bool,
    /// The folder whose entries are being measured.
    for_folder: PathBuf,
    cancel: Option<Arc<AtomicBool>>,
}

impl Sizes {
    pub fn get(&self, p: &Path) -> Option<u64> {
        self.done.get(p).copied()
    }

    /// Something inside `dir` changed: sizes of it, of what is inside it and of its parents are
    /// stale.
    pub fn invalidate(&mut self, dir: &Path) {
        self.done
            .retain(|p, _| !p.starts_with(dir) && !dir.starts_with(p));
    }

    pub fn clear(&mut self) {
        self.done.clear();
    }
}

impl App {
    /// Queues the visible folders and keeps the worker going. Cheap when nothing is new.
    pub fn sync_folder_sizes(&mut self) {
        if !self.settings.show_folder_sizes {
            if self.sizes.busy || !self.sizes.queue.is_empty() {
                self.cancel_sizes();
            }
            return;
        }
        let folder = self.explorer.active().path().to_path_buf();
        if self.sizes.for_folder != folder {
            self.cancel_sizes();
            self.sizes.for_folder = folder;
        }
        let want: Vec<PathBuf> = self
            .explorer
            .active()
            .visible()
            .filter(|e| e.kind == trailmix_core::EntryKind::Dir)
            .map(|e| e.path.clone())
            .filter(|p| !self.sizes.done.contains_key(p) && !self.sizes.queued.contains(p))
            .take(MAX_PER_FOLDER)
            .collect();
        for p in want {
            self.sizes.queued.insert(p.clone());
            self.sizes.queue.push_back(p);
        }
        if self.sizes.busy || self.sizes.queue.is_empty() {
            return;
        }
        let Some(path) = self.sizes.queue.pop_front() else {
            return;
        };
        let cancel = self
            .sizes
            .cancel
            .get_or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone();
        self.sizes.busy = true;
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-folder-size", move || {
            let size = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut measured = None;
                trailmix_core::props::describe(std::slice::from_ref(&path), &cancel, &mut |d| {
                    if d.done {
                        measured = Some(d.size);
                    }
                });
                measured
            }))
            .ok()
            .flatten();
            let _ = tx.send(Msg::FolderSize { path, size });
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.sizes.busy = false;
        }
    }

    fn cancel_sizes(&mut self) {
        if let Some(c) = self.sizes.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.sizes.queue.clear();
        self.sizes.queued.clear();
        // The worker answers (with no size) and clears `busy` itself.
    }

    pub fn on_folder_size(&mut self, path: PathBuf, size: Option<u64>) {
        self.sizes.busy = false;
        self.sizes.queued.remove(&path);
        if let Some(n) = size {
            self.sizes.done.insert(path, n);
        }
    }

    pub fn set_show_folder_sizes(&mut self, on: bool) {
        self.settings.show_folder_sizes = on;
        self.save_settings();
        if !on {
            self.cancel_sizes();
        }
    }
}
