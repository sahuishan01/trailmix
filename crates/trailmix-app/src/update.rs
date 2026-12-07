//! Self-update from GitHub Releases: check in the background, offer in the status bar, download
//! and verify on a worker, then hand over to the silent installer.

use crate::app::{App, Msg};
use trailmix_update::{Release, Version};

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
            let res = trailmix_update::download(&rel, &dir);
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
            Ok(()) => self.info = Some("Installing the update; Trailmix will restart".into()),
            Err(e) => {
                self.notice = Some(e);
                // Back to the offer so the user can retry.
                if let Update::Downloading(r) | Update::Ready(r, _) = self.update.clone() {
                    self.update = Update::Available(r);
                }
            }
        }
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
