//! Self-update from GitHub Releases: check in the background, offer in the status bar, download
//! and verify on a worker, then hand over to the silent installer.

use crate::app::{App, Msg};
use trailmix_update::{Release, Version};

/// Shortest and longest automatic check interval, in seconds (GitHub limits unauthenticated
/// requests to 60 an hour).
pub const MIN_INTERVAL_SECS: u64 = 60;
pub const MAX_INTERVAL_SECS: u64 = 30 * 24 * 3600;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Update {
    #[default]
    Idle,
    Available(Release),
    Downloading(Release),
    /// Downloaded and verified: Install starts it at once.
    Ready(Release, std::path::PathBuf),
}

impl App {
    /// Asks GitHub for a newer release. `manual` also reports "up to date" and failures.
    pub fn check_for_updates(&mut self, manual: bool) {
        if !manual && trailmix_update::is_local_build() {
            return;
        }
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let pre = self.settings.update_prereleases;
        if manual {
            self.info = Some("Checking for updates…".into());
        }
        let _ = rune::task::spawn("trailmix-update-check", move || {
            let msg = match trailmix_update::check(Version::current(), pre) {
                Ok(c) => Msg::UpdateChecked {
                    release: c.release,
                    newest: c.newest,
                    manual,
                },
                Err(e) if manual => Msg::Notice(e),
                Err(_) => return,
            };
            let _ = tx.send(msg);
            if let Some(w) = &waker {
                w();
            }
        });
    }

    /// Installs the offered update: instantly when it is already downloaded, otherwise it is
    /// downloaded and verified first.
    pub fn install_update(&mut self) {
        match self.update.clone() {
            Update::Ready(rel, path) => {
                let res = trailmix_update::launch(&path);
                if res.is_err() {
                    self.update = Update::Available(rel);
                }
                self.on_update_installed(res);
            }
            Update::Available(rel) => {
                if !cfg!(windows) {
                    let _ = trailmix_open::open_default(std::path::Path::new(&rel.page));
                    return;
                }
                self.start_download(rel, true);
            }
            _ => {}
        }
    }

    fn start_download(&mut self, rel: Release, then_install: bool) {
        self.update = Update::Downloading(rel.clone());
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let _ = rune::task::spawn("trailmix-update-download", move || {
            let dir = std::env::temp_dir().join("trailmix-update");
            prune_old_updates(&dir, None);
            let res = trailmix_update::download(&rel, &dir);
            if let Ok(ref path) = res {
                prune_old_updates(&dir, Some(path));
            }
            let _ = tx.send(Msg::UpdateDownloaded {
                release: rel,
                res,
                then_install,
            });
            if let Some(w) = &waker {
                w();
            }
        });
    }

    pub fn on_update_downloaded(
        &mut self,
        release: Release,
        res: Result<std::path::PathBuf, String>,
        then_install: bool,
    ) {
        match res {
            Ok(path) => {
                self.update = Update::Ready(release, path);
                if then_install {
                    self.install_update();
                }
            }
            Err(e) => {
                self.notice = Some(e);
                self.update = Update::Available(release);
            }
        }
    }

    pub fn on_update_checked(
        &mut self,
        release: Option<Release>,
        newest: Option<Version>,
        manual: bool,
    ) {
        match release {
            Some(r) => {
                if manual {
                    self.info = Some(format!("Trailmix {} is available", r.version));
                }
                let fresh = !matches!(&self.update, Update::Available(o) | Update::Ready(o, _) | Update::Downloading(o) if o.version == r.version);
                if fresh {
                    self.update = Update::Available(r.clone());
                    if self.settings.auto_download_updates && cfg!(windows) {
                        self.start_download(r, false);
                    }
                }
            }
            None => {
                if manual {
                    self.info = Some(format!(
                        "Trailmix {} is up to date (newest on GitHub: {})",
                        Version::current(),
                        newest.map_or_else(|| "unknown".to_string(), |v| v.to_string())
                    ));
                }
            }
        }
    }

    pub fn on_update_installed(&mut self, res: Result<(), String>) {
        match res {
            Ok(()) => {
                self.info = Some("Installing the update; Trailmix will restart".into());
                // Leave so the installer can replace the files at once; it starts the new
                // version when it is done.
                #[cfg(all(windows, not(test)))]
                {
                    self.save_settings();
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        std::process::exit(0);
                    });
                }
            }
            Err(e) => {
                self.notice = Some(e);
                // Back to the offer so the user can retry.
                if let Update::Downloading(r) | Update::Ready(r, _) = self.update.clone() {
                    self.update = Update::Available(r);
                }
            }
        }
    }

    /// Runs the periodic check: once the interval (plus its random delay) has passed since the
    /// last one. Called from every poll; cheap when nothing is due.
    pub fn tick_update_check(&mut self, now: f64) {
        if !self.settings.check_updates || self.settings.update_interval_secs == 0 {
            self.next_update_check = None;
            return;
        }
        match self.next_update_check {
            None => self.next_update_check = Some(now + self.update_delay_secs()),
            Some(at) if now >= at => {
                self.check_for_updates(false);
                self.next_update_check = Some(now + self.update_delay_secs());
            }
            Some(_) => {}
        }
    }

    /// The wait until the next check: the interval plus a fresh random number of milliseconds
    /// (up to 10% of it, between 1 s and 5 min) chosen anew every time, so installs drift apart
    /// instead of all asking GitHub at the same moment.
    pub fn update_delay_secs(&self) -> f64 {
        let interval_ms = u64::from(self.settings.update_interval_secs) * 1000;
        let max_jitter = (interval_ms / 10).clamp(1_000, 300_000) as u32;
        interval_ms as f64 / 1000.0 + f64::from(random_below(max_jitter)) / 1000.0
    }

    /// Applies what is typed in the interval box: whole seconds, 0 for "only at start",
    /// otherwise 60 to 30 days. Anything else is corrected and said so.
    pub fn commit_update_interval(&mut self) {
        let digits: String = self
            .interval_edit
            .text
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        let secs = match digits.parse::<u64>() {
            Ok(n) => n,
            Err(_) => u64::from(self.settings.update_interval_secs),
        };
        let fixed = if secs == 0 {
            0
        } else {
            secs.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS)
        };
        if fixed != secs {
            self.info = Some(format!(
                "The interval must be 0 or between {MIN_INTERVAL_SECS} and {MAX_INTERVAL_SECS} seconds; using {fixed}"
            ));
        }
        self.settings.update_interval_secs = fixed as u32;
        self.interval_edit = rune::TextEdit::new(fixed.to_string());
        self.next_update_check = None;
        self.save_settings();
    }

    pub fn set_check_updates(&mut self, on: bool) {
        self.settings.check_updates = on;
        self.save_settings();
    }

    pub fn set_auto_download_updates(&mut self, on: bool) {
        self.settings.auto_download_updates = on;
        self.save_settings();
        // Turning it on fetches an update that is already on offer.
        if let (true, true, Update::Available(r)) = (on, cfg!(windows), self.update.clone()) {
            self.start_download(r, false);
        }
    }

    pub fn set_update_prereleases(&mut self, on: bool) {
        self.settings.update_prereleases = on;
        self.save_settings();
    }
}

/// A random number in `0..=max` (no `rand` crate: the standard library's randomly seeded hasher
fn prune_old_updates(dir: &std::path::Path, keep: Option<&std::path::Path>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if keep.is_some_and(|k| k == p) {
            continue;
        }
        let _ = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
    }
}

/// is plenty for spreading out requests).
pub fn random_below(max: u32) -> u32 {
    use std::hash::{BuildHasher, Hasher};
    if max == 0 {
        return 0;
    }
    let r = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    (r % (u64::from(max) + 1)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_random_delay_stays_within_bounds_and_varies() {
        assert_eq!(random_below(0), 0);
        let v: Vec<u32> = (0..50).map(|_| random_below(1000)).collect();
        assert!(v.iter().all(|&x| x <= 1000));
        assert!(v.iter().any(|&x| x != v[0]), "not constant");
    }
}
