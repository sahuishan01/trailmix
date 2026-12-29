//! Browsing a zip like a folder: it is unpacked (safely, by `trailmix-archive`) into a cache
//! folder and that folder opens in the tab. The zip itself is never changed; the cache is a
//! copy, and old ones are swept at start.

use crate::app::{App, Msg};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};
use trailmix_explorer::Command;

const KEEP: Duration = Duration::from_secs(3 * 24 * 3600);

fn cache_root() -> PathBuf {
    std::env::temp_dir().join("trailmix-archives")
}

/// A folder name for this exact zip: changes when the file is replaced or edited.
fn cache_dir(zip: &Path) -> PathBuf {
    let meta = std::fs::metadata(zip).ok();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    zip.hash(&mut h);
    meta.as_ref().map(std::fs::Metadata::len).hash(&mut h);
    meta.and_then(|m| m.modified().ok()).hash(&mut h);
    let stem = zip
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".into());
    cache_root().join(format!("{:016x}", h.finish())).join(stem)
}

/// Removes unpacked archives nobody has opened for a few days.
pub fn sweep() {
    let Ok(rd) = std::fs::read_dir(cache_root()) else {
        return;
    };
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > KEEP);
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

static ARCHIVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl App {
    pub fn open_archive(&mut self, zip: PathBuf) {
        let dir = cache_dir(&zip);
        if dir.is_dir() {
            return self.archive_ready(zip, dir, None);
        }
        if !self.opening_archives.insert(dir.clone()) {
            return;
        }
        self.info = Some(format!(
            "Opening {}…",
            zip.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let seq = ARCHIVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let work = {
            let (zip, dir) = (zip.clone(), dir.clone());
            move || {
                let cancel = AtomicBool::new(false);
                let parent = dir.parent().unwrap_or(&dir);
                let partial = dir.with_file_name(format!(
                    ".{}.partial-{}-{seq}",
                    dir.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "archive".into()),
                    std::process::id(),
                ));
                let _ = std::fs::remove_dir_all(&partial);
                let error = std::fs::create_dir_all(parent)
                    .map_err(|e| e.to_string())
                    .and_then(|()| {
                        trailmix_archive::extract(&zip, &partial, &cancel, &mut |_| {})
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    })
                    .and_then(|()| {
                        if dir.is_dir() {
                            let _ = std::fs::remove_dir_all(&partial);
                            Ok(())
                        } else {
                            std::fs::rename(&partial, &dir).map_err(|e| {
                                let _ = std::fs::remove_dir_all(&partial);
                                e.to_string()
                            })
                        }
                    })
                    .err();
                let _ = tx.send(Msg::Archive { zip, dir, error });
                if let Some(w) = &waker {
                    w();
                }
            }
        };
        if let Err(e) = rune::task::spawn("trailmix-archive", work) {
            self.opening_archives.remove(&dir);
            self.notice = Some(format!("Could not start a background task: {e}"));
        }
    }

    pub(crate) fn archive_ready(&mut self, zip: PathBuf, dir: PathBuf, error: Option<String>) {
        self.opening_archives.remove(&dir);
        if let Some(e) = error {
            let _ = std::fs::remove_dir_all(&dir);
            self.info = None;
            self.notice = Some(format!("Could not open {}: {e}", zip.display()));
            return;
        }
        // The zip's own folder name is inside the cache folder; open that.
        self.dispatch(Command::NewTab);
        self.dispatch(Command::Navigate(dir));
        self.info = Some(format!(
            "Browsing a copy of {}. Changes here are not saved into the archive; use Extract to keep files.",
            zip.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
    }
}
