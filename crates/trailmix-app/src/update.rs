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
                Ok(r) => Msg::UpdateChecked { release: r, manual },
                Err(e) if manual => Msg::Notice(e),
                Err(_) => return,
            };
            let _ = tx.send(msg);
            if let Some(w) = &waker {
                w();
            }
        });
    }

    /// Downloads the offered installer, verifies it and starts it.
    pub fn install_update(&mut self) {
        let Update::Available(rel) = self.update.clone() else {
            return;
        };
        if !cfg!(windows) {
            let _ = trailmix_open::open_default(std::path::Path::new(&rel.page));
            return;
        }
        self.update = Update::Downloading(rel.clone());
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let _ = rune::task::spawn("trailmix-update-install", move || {
            let dir = std::env::temp_dir().join("trailmix-update");
            let res =
                trailmix_update::download(&rel, &dir).and_then(|p| trailmix_update::launch(&p));
            let _ = tx.send(Msg::UpdateInstalled(res));
            if let Some(w) = &waker {
                w();
            }
        });
    }

    pub fn on_update_checked(&mut self, release: Option<Release>, manual: bool) {
        match release {
            Some(r) => {
                if manual {
                    self.info = Some(format!("Trailmix {} is available", r.version));
                }
                self.update = Update::Available(r);
            }
            None => {
                if manual {
                    self.info = Some("Trailmix is up to date".into());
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
                if let Update::Downloading(r) = self.update.clone() {
                    self.update = Update::Available(r);
                }
            }
        }
    }

    pub fn set_check_updates(&mut self, on: bool) {
        self.settings.check_updates = on;
        self.save_settings();
    }

    pub fn set_update_prereleases(&mut self, on: bool) {
        self.settings.update_prereleases = on;
        self.save_settings();
    }
}
