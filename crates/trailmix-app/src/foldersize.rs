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
/// Cap cached folder sizes so long sessions never accumulate unbounded paths.
const MAX_DONE_CACHE: usize = 4096;

#[derive(Default)]
pub struct Sizes {
    pub done: std::collections::HashMap<PathBuf, u64>,
    queue: std::collections::VecDeque<PathBuf>,
    queued: HashSet<PathBuf>,
    busy: bool,
    /// Open folder paths (active + optional split partner) whose entries are being measured.
    for_folders: [Option<PathBuf>; 2],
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
        let active_dir = self.explorer.active().path().to_path_buf();
        let partner_dir = self.explorer.partner().map(|t| t.path().to_path_buf());
        let mut current = [Some(active_dir.clone()), partner_dir.clone()];
        if current[0] > current[1] {
            current.swap(0, 1);
        }
        if self.sizes.for_folders != current {
            self.cancel_sizes();
            self.sizes.for_folders = current;
        }
        let room = MAX_PER_FOLDER.saturating_sub(self.sizes.queued.len());
        if room > 0 {
            let mut want: Vec<PathBuf> = Vec::new();
            for tab in [Some(self.explorer.active()), self.explorer.partner()]
                .into_iter()
                .flatten()
            {
                for e in tab.visible() {
                    if want.len() >= room {
                        break;
                    }
                    if e.kind == trailmix_core::EntryKind::Dir
                        && !self.sizes.done.contains_key(&e.path)
                        && !self.sizes.queued.contains(&e.path)
                    {
                        want.push(e.path.clone());
                    }
                }
            }
            for p in want {
                if self.sizes.queued.insert(p.clone()) {
                    self.sizes.queue.push_back(p);
                }
            }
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
            if self.sizes.done.len() >= MAX_DONE_CACHE {
                let keep_a = self.explorer.active().path().to_path_buf();
                let keep_b = self.explorer.partner().map(|t| t.path().to_path_buf());
                self.sizes.done.retain(|p, _| {
                    p.starts_with(&keep_a) || keep_b.as_ref().is_some_and(|b| p.starts_with(b))
                });
                if self.sizes.done.len() >= MAX_DONE_CACHE {
                    self.sizes.done.clear();
                }
            }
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
