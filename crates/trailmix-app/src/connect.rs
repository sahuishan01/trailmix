//! Opening a place typed in the address bar: a folder, a network share, or a server address.
//! Slow or hanging network work runs on a worker, never on the UI thread.

use crate::app::{App, Msg};
use std::path::PathBuf;
use trailmix_core::network::{Plan, Platform, plan};
use trailmix_explorer::Command;

impl App {
    pub fn connect_to(&mut self, typed: &str) {
        let runtime = std::env::var("XDG_RUNTIME_DIR").ok();
        self.connect_plan(plan(typed, Platform::current(), runtime.as_deref()), typed);
    }

    pub(crate) fn connect_plan(&mut self, p: Plan, typed: &str) {
        match p {
            Plan::Go(path) => {
                // A local folder opens at once; a share can take a while, so ask a worker.
                let network = path.to_string_lossy().starts_with(r"\\");
                if !network {
                    if path.is_dir() {
                        self.dispatch(Command::Navigate(path));
                    } else {
                        self.notice = Some(format!("{typed} is not a folder"));
                    }
                    return;
                }
                self.info = Some(format!("Connecting to {typed}…"));
                self.spawn_connect(path, true, None);
            }
            Plan::Mount { url, path } => {
                self.info = Some(format!("Connecting to {url}…"));
                self.spawn_connect(path, true, Some(url));
            }
            Plan::HandOff(url) => {
                #[cfg(target_os = "macos")]
                let _ = std::process::Command::new("open").arg(&url).spawn();
                self.info = Some(format!(
                    "Asked the system to connect to {url}; it appears under /Volumes"
                ));
            }
            Plan::Unsupported(why) => self.notice = Some(why),
        }
    }

    fn spawn_connect(&mut self, path: PathBuf, pin: bool, mount: Option<String>) {
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let work = move || {
            let mut error = None;
            if let Some(url) = &mount {
                match std::process::Command::new("gio")
                    .args(["mount", url])
                    .output()
                {
                    Ok(o) if o.status.success() => {}
                    Ok(o) => {
                        error = Some(
                            String::from_utf8_lossy(&o.stderr)
                                .trim()
                                .lines()
                                .next()
                                .unwrap_or("could not mount")
                                .to_string(),
                        )
                    }
                    Err(_) => error = Some("needs the `gio` tool (GVfs) to mount servers".into()),
                }
            }
            if error.is_none() && !path.is_dir() {
                error = Some(
                    if path
                        .to_string_lossy()
                        .to_lowercase()
                        .starts_with(r"\\sshfs")
                    {
                        // SFTP on Windows is SSHFS-Win's job; say what is needed rather than guess.
                        "SFTP needs SSHFS-Win and WinFsp (winget install WinFsp.WinFsp SSHFS-Win.SSHFS-Win), \
                     and the server must accept your key or password"
                        .into()
                    } else {
                        "the server did not answer, or the folder does not exist".into()
                    },
                );
            }
            let _ = tx.send(Msg::Connected { path, pin, error });
            if let Some(w) = &waker {
                w();
            }
        };
        if let Err(e) = rune::task::spawn("trailmix-connect", work) {
            self.notice = Some(format!("Could not start a background task: {e}"));
        }
    }

    pub(crate) fn connected(&mut self, path: PathBuf, pin: bool, error: Option<String>) {
        if let Some(e) = error {
            self.info = None;
            self.notice = Some(format!("Could not connect: {e}"));
            return;
        }
        self.dispatch(Command::Navigate(path.clone()));
        if pin {
            self.pin(path);
        }
        self.info = Some("Connected; the location is pinned in the sidebar".into());
    }
}
