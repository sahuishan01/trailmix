//! Application state, and the glue between the pure explorer state machine and the outside
//! world: directory listings run on worker threads and come back through a channel.

use rune::{TextEdit, Waker};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use trailmix_core::{Entry, ListOptions, list_dir};
use trailmix_explorer::{Command, Effect, Explorer, TabId};
use trailmix_settings::Settings;
use trailmix_theme::Theme;

pub enum Msg {
    Chunk { tab: TabId, generation: u64, entries: Vec<Entry>, first: bool },
    Done { tab: TabId, generation: u64, empty: bool },
    Failed { tab: TabId, generation: u64, error: String },
}

pub struct App {
    pub settings: Settings,
    pub theme: Theme,
    pub explorer: Explorer,
    pub editing_address: bool,
    pub address: TextEdit,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: Option<Waker>,
    startup: Vec<Effect>,
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("trailmix").join("settings.toml")
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl App {
    pub fn new(start: PathBuf, settings: Settings) -> App {
        let theme = Theme::find_builtin(&settings.theme).unwrap_or_else(Theme::dark);
        let (explorer, startup) = Explorer::new(start, settings.show_hidden_files);
        let (tx, rx) = channel();
        App { settings, theme, explorer, editing_address: false, address: TextEdit::new(""), tx, rx, waker: None, startup }
    }

    /// Called once the window can be woken from other threads: starts the first listing.
    pub fn attach(&mut self, waker: Waker) {
        self.waker = Some(waker);
        for fx in std::mem::take(&mut self.startup) {
            self.run(fx);
        }
    }

    pub fn dispatch(&mut self, cmd: Command) {
        for fx in self.explorer.update(cmd) {
            self.run(fx);
        }
    }

    fn run(&mut self, fx: Effect) {
        match fx {
            Effect::List { tab, generation, path, show_hidden } => {
                let tx = self.tx.clone();
                let wake = self.waker.clone();
                let poke = move || {
                    if let Some(w) = &wake {
                        w()
                    }
                };
                let spawned = rune::task::spawn("trailmix-list", move || {
                    let mut first = true;
                    let opts = ListOptions { show_hidden };
                    let result = list_dir(&path, &opts, 500, |entries| {
                        let _ = tx.send(Msg::Chunk { tab, generation, entries, first });
                        first = false;
                        poke();
                    });
                    let _ = tx.send(match result {
                        Ok(_) => Msg::Done { tab, generation, empty: first },
                        Err(e) => Msg::Failed { tab, generation, error: e.to_string() },
                    });
                    poke();
                });
                if let Err(e) = spawned {
                    self.explorer.apply_error(tab, generation, e.to_string());
                }
            }
            // Opening a file with the OS default handler comes with file operations.
            Effect::Open(_) => {}
        }
    }

    /// Drains finished work. Returns whether anything visible changed.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                Msg::Chunk { tab, generation, entries, first } => {
                    self.explorer.apply_listing(tab, generation, entries, first, false)
                }
                Msg::Done { tab, generation, empty } => {
                    self.explorer.apply_listing(tab, generation, Vec::new(), empty, true)
                }
                Msg::Failed { tab, generation, error } => self.explorer.apply_error(tab, generation, error),
            }
        }
        changed
    }

    pub fn toggle_theme(&mut self) {
        let next = if self.theme.dark { Theme::light() } else { Theme::dark() };
        self.settings.theme = next.id.clone();
        self.theme = next;
        // Failing to persist must never break the UI.
        let _ = self.settings.save(&config_path());
    }

    pub fn begin_address_edit(&mut self) {
        self.address = TextEdit::new(self.explorer.active().path().to_string_lossy().as_ref());
        self.editing_address = true;
    }

    pub fn commit_address_edit(&mut self) {
        self.editing_address = false;
        let typed = PathBuf::from(self.address.text.trim());
        if typed.is_dir() {
            self.dispatch(Command::Navigate(typed));
        }
    }
}

impl App {
    pub fn activate_tab(&mut self, id: TabId) {
        if let Some(i) = self.explorer.tabs().iter().position(|t| t.id == id) {
            self.explorer.set_active(i);
        }
    }
}

impl App {
    /// Lists `path` on this thread and shows it, for headless scenes and tests that cannot wait
    /// for a worker thread.
    pub fn show_sync(&mut self, path: PathBuf) {
        let (explorer, fx) = Explorer::new(path, self.settings.show_hidden_files);
        self.explorer = explorer;
        // The startup listing belonged to the explorer just replaced.
        self.startup.clear();
        if let Some(Effect::List { tab, generation, path, show_hidden }) = fx.into_iter().next() {
            let mut first = true;
            let res = list_dir(&path, &ListOptions { show_hidden }, 500, |entries| {
                self.explorer.apply_listing(tab, generation, entries, first, false);
                first = false;
            });
            match res {
                Ok(_) => self.explorer.apply_listing(tab, generation, Vec::new(), first, true),
                Err(e) => self.explorer.apply_error(tab, generation, e.to_string()),
            }
        }
    }
}

/// A folder with a mix of files for screenshots.
pub fn demo_dir() -> PathBuf {
    // Unique per call so tests running in parallel never delete each other's folder.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("trailmix-demo-{}-{n}", std::process::id())).join("Projects");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    for sub in ["notes", "photos", "src", "target"] {
        let _ = std::fs::create_dir(d.join(sub));
    }
    for (name, kb) in [("README.md", 4), ("Cargo.toml", 1), ("report-2024.pdf", 2300), ("budget.xlsx", 88), ("holiday.mp4", 51200), ("todo.txt", 1)] {
        let _ = std::fs::write(d.join(name), vec![b'x'; kb * 1024]);
    }
    d
}
