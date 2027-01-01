//! Application state, and the glue between the pure explorer state machine and the outside
//! world: directory listings run on worker threads and come back through a channel.

use crate::jobs::{self, JobId, JobKind, JobState, Outcome, PendingConflict, Trash};
use rune::{TextEdit, Waker};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use trailmix_core::ops::{Progress, Resolution, Undos};
use trailmix_core::props::Details;
use trailmix_core::{Entry, ListOptions, list_dir};
use trailmix_explorer::menu::{MenuAction, MenuItem, Target};
use trailmix_explorer::{Command, Effect, Explorer, TabId};
use trailmix_open::AppEntry;
use trailmix_settings::Settings;
use trailmix_theme::Theme;

pub enum Msg {
    Chunk {
        tab: TabId,
        generation: u64,
        entries: Vec<Entry>,
        first: bool,
    },
    Done {
        tab: TabId,
        generation: u64,
        empty: bool,
    },
    Failed {
        tab: TabId,
        generation: u64,
        error: String,
    },
    JobProgress {
        job: JobId,
        progress: Progress,
    },
    JobConflict(PendingConflict),
    /// `tm <path>` from a terminal asked this window to show a path.
    OpenPath(PathBuf),
    JobDone {
        job: JobId,
        out: Outcome,
    },
    /// A watched folder changed on disk.
    DirChanged(PathBuf),
    /// A message for the status bar from a background thread (usually an error).
    Notice(String),
    Props {
        token: u64,
        details: Details,
    },
    PluginStaged(Result<crate::plugininstall::Staged, String>),
    PluginShared(Result<PathBuf, String>),
    /// SHA-256 of the file shown in Properties (`None`: it could not be read).
    Checksum {
        token: u64,
        hex: Option<String>,
    },
    AppIcon(Vec<u8>),
    PlacesReady {
        drives: Option<Vec<trailmix_core::places::Place>>,
        space: Vec<(PathBuf, trailmix_core::places::Space)>,
    },
    FolderSize {
        path: PathBuf,
        size: Option<u64>,
    },
    DiskScanProgress {
        tab_id: u64,
        scan_id: u64,
        root: PathBuf,
        progress: crate::diskanalyzer::DiskScanProgress,
    },
    DiskScanDone {
        tab_id: u64,
        scan_id: u64,
        root: PathBuf,
        graph: crate::diskanalyzer::DiskGraph,
    },
    DiskDeleteDone {
        tab_id: u64,
        scan_id: u64,
        root: PathBuf,
        node_id: crate::diskanalyzer::NodeId,
        result: Result<(), String>,
    },
    DupesProgress {
        token: u64,
        p: trailmix_core::dupes::Progress,
    },
    DupesDone {
        token: u64,
        found: Option<Vec<trailmix_core::dupes::Group>>,
    },
    UpdateChecked {
        release: Option<trailmix_update::Release>,
        newest: Option<trailmix_update::Version>,
        manual: bool,
    },
    UpdateDownloaded {
        release: trailmix_update::Release,
        res: Result<PathBuf, String>,
        then_install: bool,
    },
    Preview {
        token: u64,
        content: trailmix_core::preview::Preview,
    },
    Plugin(trailmix_plugin::Event),
    /// A server location finished connecting (or failed).
    Connected {
        path: PathBuf,
        pin: bool,
        error: Option<String>,
    },
    /// A zip finished unpacking into the browsing cache (or failed).
    Archive {
        zip: PathBuf,
        dir: PathBuf,
        error: Option<String>,
    },
    SearchBatch {
        token: u64,
        hits: Vec<trailmix_core::search::Hit>,
    },
    SearchDone {
        token: u64,
        end: trailmix_core::search::SearchEnd,
    },
    /// A non-system, non-noisy file-system change event from the live watcher.
    FileEvent(trailmix_watch::FileEvent),
    /// User chose Quit from the system tray menu.
    Quit,
}

/// Which primary content pane fills the main window area below/beside the tab bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivePane {
    #[default]
    Files,
    Web,
    DiskAnalyzer(u64),
    PluginUi,
}

/// The open right-click menu.
pub struct MenuState {
    pub x: f32,
    pub y: f32,
    pub items: Vec<MenuItem>,
    /// Apps that can open the target file (Linux); empty elsewhere.
    pub apps: Vec<AppEntry>,
    /// Whether the OS offers a "choose an app" dialog.
    pub chooser: bool,
    pub sub_open: bool,
    pub target: Option<PathBuf>,
    /// Keyboard highlight: index into `items`.
    pub hot: Option<usize>,
    /// When the menu opened, used to animate marquee scrolling for long labels.
    pub opened_at: std::time::Instant,
    /// Overflowing menu label scroll keys -> max horizontal scroll extent (`at.max[0]`).
    pub label_scroll: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, f32>>>,
}

/// The Properties panel.
/// The checksum row of the Properties panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checksum {
    Idle,
    Working,
    Done(String),
    Failed,
}

pub struct Props {
    token: u64,
    /// The single file shown, if it is one (only files have a checksum).
    pub file: Option<PathBuf>,
    pub checksum: Checksum,
    pub details: Details,
    cancel: Arc<AtomicBool>,
}

pub struct App {
    pub settings: Settings,
    /// Where `settings` is saved.
    pub config_path: PathBuf,
    pub theme: Theme,
    pub explorer: Explorer,
    pub editing_address: bool,
    pub address: TextEdit,
    /// Text of the inline rename box.
    pub rename_edit: TextEdit,
    rename_for: Option<trailmix_core::EntryId>,
    pub jobs: Vec<JobState>,
    pub conflict: Option<PendingConflict>,
    conflict_queue: std::collections::VecDeque<PendingConflict>,
    /// One entry per user action, newest last.
    /// The colour the folder list is narrowed to, if any.
    pub label_filter: Option<String>,
    /// What has been typed to jump to a file, and when the last letter came.
    pub type_buf: (String, Option<std::time::Instant>),
    /// Zoom of the previewed image: 1 fits the pane.
    pub preview_zoom: f32,
    /// Page of a PDF the preview shows (zero-based).
    pub pdf_page: usize,
    /// Quick Look (Space) is showing the selected item large.
    pub quick_look: bool,
    /// A plugin package waiting for the user to approve it.
    pub plugin_install: Option<crate::plugininstall::Staged>,
    pub(crate) keep_pdf_page: bool,
    /// Archive cache directories currently being unpacked in the background (prevents races).
    pub(crate) opening_archives: std::collections::HashSet<PathBuf>,
    /// Per-tab cancellation flags for in-flight directory listings (`Effect::List`).
    pub(crate) list_cancels:
        std::collections::HashMap<TabId, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Remaining `(id, source)` plugins queued by "Check for updates".
    pub(crate) pending_plugin_updates: std::collections::VecDeque<(String, String)>,
    /// Command ids behind the plugin items of the open menu (`MenuAction::Plugin(i)`).
    pub plugin_menu: Vec<String>,
    /// Themes the user made or imported (`<config dir>/themes/*.toml`).
    pub custom_themes: Vec<Theme>,
    pub workspaces: trailmix_settings::workspaces::Workspaces,
    /// How a new window is opened for a torn-off tab (`None`: start another process).
    pub new_window: Option<NewWindow>,
    undo_stack: Vec<Undos>,
    redo_stack: Vec<Undos>,
    /// A short message about the last operation (usually an error), shown in the status bar.
    pub notice: Option<String>,
    /// A calm message ("Copied path"), shown in the status bar.
    pub info: Option<String>,
    pub menu: Option<MenuState>,
    pub plugins: Option<Arc<trailmix_plugin::Host>>,
    /// Host-managed, lazily initialized native WebView tabs requested by a permitted plugin.
    pub web_tabs: Vec<WebTab>,
    pub web_active: usize,
    pub next_web_tab: u64,
    /// Milliseconds-interval CPU / GPU / RAM sampler for the optional floating HUD (created lazily).
    #[cfg_attr(windows, allow(dead_code))]
    pub perf_sampler: Option<trailmix_material::perf::Sampler>,
    pub perf_sample: trailmix_material::perf::Sample,
    pub perf_last_at: f64,
    #[cfg_attr(windows, allow(dead_code))]
    pub perf_pos: Option<[f32; 2]>,
    #[cfg_attr(windows, allow(dead_code))]
    pub perf_drag_origin: [f32; 2],
    /// Whether the WebView bar/pane is currently shown (hiding suspends it).
    pub webview_visible: bool,
    /// Editable URL bar text for the WebView space.
    pub webview_url: TextEdit,
    /// Viewport bounds recorded by `view()` for the embedded native WebView.
    pub webview_bounds: std::cell::Cell<trailmix_webview::Bounds>,
    pub plugin_problems: Vec<String>,
    /// How the plugin command being run was started (shortcut, palette or menu).
    pub plugin_trigger: (trailmix_plugin::Via, Option<String>),
    /// Cells plugins filled in: (column, path) -> (modified time it was computed for, text).
    pub column_cells:
        std::collections::HashMap<(String, PathBuf), (Option<std::time::SystemTime>, String)>,
    /// Cells already asked for, with the modified time, so nothing is asked twice.
    pub column_asked: std::collections::HashMap<(String, PathBuf), Option<std::time::SystemTime>>,
    pub search: Option<crate::find::SearchUi>,
    /// A control `poll` should focus as soon as it exists in the tree.
    pub want_focus: Option<(String, u8)>,
    /// Entry selected by type-ahead that should be scrolled into view.
    pub(crate) pending_scroll: Option<trailmix_core::EntryId>,
    /// The folder row a drag is hovering over (highlighted as a drop target).
    pub drop_over: Option<PathBuf>,
    /// Keeps the command-line endpoint alive (and removes it on exit).
    instance: Option<trailmix_instance::Handle>,
    /// Keeps the Windows system tray icon alive while background mode is enabled.
    tray: Option<trailmix_material::TrayHandle>,
    /// Native global open hotkey handle (stays active while minimized or in tray).
    #[cfg_attr(test, allow(dead_code))]
    hotkey: Option<trailmix_material::HotkeyHandle>,
    /// Error from the last global hotkey registration attempt, shown in Settings.
    pub hotkey_error: Option<String>,
    /// True while the window is hidden to the tray with caches shed.
    pub in_background: bool,
    /// True when launched with `--background` (auto-start on login).
    pub started_hidden: bool,
    /// Which dedicated pane currently occupies the main content area.
    pub active_pane: ActivePane,
    /// Set by `app.quit` or the tray Quit action so `poll()` exits the event loop.
    pub want_quit: bool,
    /// `[offset, max offset, viewport]` of the left and right list, as the lists last reported.
    pub scroll_pos: [std::rc::Rc<std::cell::Cell<[f32; 3]>>; 2],
    scroll_drawn: [[f32; 3]; 2],
    pub keymap: trailmix_commands::Keymap,
    pub extra_commands: Vec<trailmix_commands::ExtraCommand>,
    pub overlays: crate::commands::Overlays,
    pub props: Option<Props>,
    /// The preview pane's current subject, once something is selected and the pane is on.
    pub(crate) preview: Option<crate::preview::PreviewState>,
    pub(crate) preview_token: u64,
    /// Share of the list area the left pane takes in split view.
    pub split_ratio: f32,
    /// Whether the window has focus (a system material is drawn only while it does).
    pub focused: bool,
    /// What this machine can draw behind the window.
    pub os: trailmix_material::Os,
    /// A material the OS draws behind our transparent window (Windows accent blur/acrylic) is on.
    pub accent_on: bool,
    /// Polls since start; the system material is asked for again at a few of them.
    pub startup_polls: u32,
    /// One-shot clock deadline (seconds) to trim cold startup pages from the OS working set.
    pub startup_trim_at: Option<f64>,
    /// The backdrop Rune reported on the last frame (for the Settings diagnostics).
    pub seen_backdrop: std::cell::Cell<rune::WindowBackdrop>,
    /// A window backdrop for Rune to apply on the next poll (a live change from Settings).
    pub pending_backdrop: Option<rune::WindowBackdrop>,
    pub places: Vec<trailmix_core::places::Place>,
    pub drive_space: std::collections::HashMap<PathBuf, trailmix_core::places::Space>,
    pub(crate) drive_space_busy: bool,
    pub(crate) drive_space_at: Option<std::time::Instant>,
    pub update: crate::update::Update,
    /// How far the user dragged each popup window from its centred spot (by dialog id).
    pub dialog_offsets: std::collections::HashMap<&'static str, (f32, f32)>,
    pub dialog_drag_from: (f32, f32),
    /// Window size as the last frame saw it (written by the view, hence a `Cell`).
    pub win_size: std::cell::Cell<[f32; 2]>,
    /// Display scale as the last frame saw it (thumbnails decode at the right size).
    pub ui_scale: std::cell::Cell<f32>,
    last_session: Option<trailmix_settings::session::Session>,
    session_saved_at: f64,
    /// Per-folder sort and grouping the user chose.
    pub folder_views: trailmix_settings::views::FolderViews,
    /// The folder each tab's view was last set for.
    pub(crate) view_applied: std::collections::HashMap<TabId, PathBuf>,
    /// Decodes images for the preview pane; set once the window can be woken.
    pub(crate) images: Option<rune::ImageCache>,
    props_token: u64,
    pub(crate) dupes_token: u64,
    pub dupes: Option<crate::dupes::Dupes>,
    pub sizes: crate::foldersize::Sizes,
    pub disk_analyzers: Vec<crate::diskanalyzer::DiskAnalyzerState>,
    pub(crate) next_disk_analyzer_id: u64,
    pub plugin_ui: crate::plugins::PluginUiState,
    pub tags: trailmix_settings::tags::Tags,
    /// When the next periodic update check is due (app clock, seconds).
    pub next_update_check: Option<f64>,
    /// The tab strip's scroll offset and its maximum.
    pub tab_scroll: std::rc::Rc<std::cell::Cell<[f32; 2]>>,
    /// The update interval box in Settings (whole seconds as typed).
    pub interval_edit: rune::TextEdit,
    pub whats_new: Option<crate::whatsnew::WhatsNew>,
    /// Folders of recently closed tabs, newest last, for Reopen closed tab.
    pub closed_tabs: Vec<PathBuf>,
    /// Final folders where the user stopped to perform an operation (newest first).
    pub recents: Vec<PathBuf>,
    /// Where a tab drag has carried its tab so far (see the tab bar).
    pub tab_drag: f32,
    /// Preview of a tab being dragged: label, pointer position, and whether it would leave the window.
    pub tab_ghost: Option<(String, f32, f32, bool)>,
    /// Text waiting to be put on the system clipboard by the next `poll`.
    pub(crate) clipboard_out: Option<String>,
    pub(crate) trash: Trash,
    watcher: Option<trailmix_watch::DirWatcher>,
    watching: bool,
    watched: std::collections::HashSet<PathBuf>,
    watched_recursive: std::collections::HashSet<PathBuf>,
    pub watch_log: std::collections::VecDeque<trailmix_watch::FileEvent>,
    watch_notice_at: Option<std::time::Instant>,
    next_job: JobId,
    pub(crate) tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub(crate) waker: Option<Waker>,
    pub(crate) startup: Vec<Effect>,
}

/// Production: the user's config file. Tests: a private file per app, so they never touch the
/// real settings or each other's.
fn default_config_path() -> PathBuf {
    #[cfg(test)]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir()
            .join(format!(
                "trailmix-test-config-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ))
            .join("settings.toml")
    }
    #[cfg(not(test))]
    config_path()
}

pub fn config_path() -> PathBuf {
    // Lets tests (and portable installs) keep settings somewhere else.
    if let Some(p) = std::env::var_os("TRAILMIX_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("trailmix").join("settings.toml")
}

pub fn session_path() -> PathBuf {
    config_path().with_file_name("session.toml")
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// One open browser tab in the WebView space. Hibernated tabs drop `host` to free RAM while
/// keeping `url`, `title`, and a lightweight `snapshot` (scroll/video position).
pub struct WebTab {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub host: Option<trailmix_webview::WebViewHost>,
    pub snapshot: Option<trailmix_webview::TabSnapshot>,
    pub last_active_at: std::time::Instant,
}

pub(crate) fn web_tab_title(url: &str) -> String {
    let host = url
        .strip_prefix("https://")
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("Web");
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        "Web".to_string()
    } else {
        host.to_string()
    }
}

/// Opens a window for a folder (replaced in tests).
pub type NewWindow = Box<dyn Fn(&std::path::Path)>;

/// Parses an RFC 2483 `text/uri-list` payload (`file://` URIs) into local paths.
#[allow(dead_code)]
fn parse_uri_list(bytes: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(rest) = line.strip_prefix("file://") else {
            continue;
        };
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let raw = rest.as_bytes();
        let mut decoded = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'%'
                && i + 2 < raw.len()
                && let (Some(hi), Some(lo)) = (
                    (raw[i + 1] as char).to_digit(16),
                    (raw[i + 2] as char).to_digit(16),
                )
            {
                decoded.push(((hi << 4) | lo) as u8);
                i += 3;
            } else {
                decoded.push(raw[i]);
                i += 1;
            }
        }
        let Ok(path) = String::from_utf8(decoded) else {
            continue;
        };
        #[cfg(windows)]
        let path = if path.len() >= 3
            && path.starts_with('/')
            && path.as_bytes()[1].is_ascii_alphabetic()
            && path.as_bytes()[2] == b':'
        {
            &path[1..]
        } else {
            path.as_str()
        };
        #[cfg(not(windows))]
        let path = path.as_str();
        out.push(trailmix_core::places::plain(std::path::Path::new(path)));
    }
    out
}

fn system_clipboard_files() -> Vec<PathBuf> {
    #[cfg(test)]
    {
        Vec::new()
    }
    #[cfg(not(test))]
    {
        rune::clipboard::clipboard_read_format("text/uri-list")
            .map(|b| parse_uri_list(&b))
            .unwrap_or_default()
    }
}

fn system_clipboard_has_files() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        rune::clipboard::clipboard_available_formats()
            .iter()
            .any(|f| f == "text/uri-list")
    }
}

impl App {
    #[cfg(test)]
    pub fn new(start: PathBuf, settings: Settings) -> App {
        App::with_trash_and_os(
            start,
            settings,
            Arc::new(trailmix_trash::SystemTrash),
            trailmix_material::Os::detect(),
        )
    }

    pub fn with_os(start: PathBuf, settings: Settings, os: trailmix_material::Os) -> App {
        App::with_trash_and_os(start, settings, Arc::new(trailmix_trash::SystemTrash), os)
    }

    #[cfg(test)]
    pub fn with_trash(start: PathBuf, settings: Settings, trash: Trash) -> App {
        App::with_trash_and_os(start, settings, trash, trailmix_material::Os::detect())
    }

    fn with_trash_and_os(
        start: PathBuf,
        settings: Settings,
        trash: Trash,
        os: trailmix_material::Os,
    ) -> App {
        let interval = settings.update_interval_secs;
        let theme = Theme::find_builtin(&settings.theme).unwrap_or_else(Theme::dark);
        let (explorer, startup) = Explorer::new(start, settings.show_hidden_files);
        let (tx, rx) = channel();
        let mut app = App {
            settings,
            config_path: default_config_path(),
            theme,
            explorer,
            editing_address: false,
            address: TextEdit::new(""),
            rename_edit: TextEdit::new(""),
            rename_for: None,
            jobs: Vec::new(),
            conflict: None,
            conflict_queue: std::collections::VecDeque::new(),
            label_filter: None,
            type_buf: Default::default(),
            preview_zoom: 1.0,
            pdf_page: 0,
            quick_look: false,
            plugin_install: None,
            keep_pdf_page: false,
            opening_archives: Default::default(),
            list_cancels: Default::default(),
            pending_plugin_updates: Default::default(),
            plugin_menu: Vec::new(),
            custom_themes: Vec::new(),
            workspaces: Default::default(),
            new_window: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            notice: None,
            info: None,
            menu: None,
            plugins: None,
            web_tabs: Vec::new(),
            web_active: 0,
            next_web_tab: 0,
            perf_sampler: None,
            perf_sample: trailmix_material::perf::Sample::default(),
            perf_last_at: 0.0,
            perf_pos: None,
            perf_drag_origin: [0.0, 0.0],
            webview_visible: false,
            webview_url: TextEdit::new(""),
            webview_bounds: std::cell::Cell::new(trailmix_webview::Bounds::default()),
            plugin_trigger: Default::default(),
            column_cells: Default::default(),
            column_asked: Default::default(),
            disk_analyzers: Vec::new(),
            next_disk_analyzer_id: 1,
            plugin_ui: Default::default(),
            plugin_problems: Vec::new(),
            search: None,
            want_focus: None,
            pending_scroll: None,
            drop_over: None,
            instance: None,
            tray: None,
            hotkey: None,
            hotkey_error: None,
            in_background: false,
            started_hidden: false,
            active_pane: ActivePane::Files,
            want_quit: false,
            scroll_pos: Default::default(),
            scroll_drawn: Default::default(),
            keymap: Default::default(),
            extra_commands: Vec::new(),
            overlays: Default::default(),
            props: None,
            preview: None,
            preview_token: 0,
            split_ratio: 0.5,
            focused: true,
            os,
            accent_on: false,
            startup_polls: 0,
            startup_trim_at: None,
            seen_backdrop: std::cell::Cell::new(rune::WindowBackdrop::None),
            pending_backdrop: None,
            places: Vec::new(),
            drive_space: Default::default(),
            drive_space_busy: false,
            drive_space_at: None,
            update: Default::default(),
            dialog_offsets: Default::default(),
            dialog_drag_from: (0.0, 0.0),
            win_size: std::cell::Cell::new([0.0, 0.0]),
            ui_scale: std::cell::Cell::new(1.0),
            last_session: None,
            session_saved_at: 0.0,
            folder_views: trailmix_settings::views::FolderViews::default(),
            view_applied: std::collections::HashMap::new(),
            images: None,
            props_token: 0,
            dupes_token: 0,
            dupes: None,
            sizes: Default::default(),
            tags: Default::default(),
            next_update_check: None,
            tab_scroll: Default::default(),
            interval_edit: rune::TextEdit::new(interval.to_string()),
            whats_new: None,
            closed_tabs: Vec::new(),
            recents: Vec::new(),
            tab_drag: 0.0,
            tab_ghost: None,
            clipboard_out: None,
            trash,
            watcher: None,
            watching: true,
            watched: Default::default(),
            watched_recursive: Default::default(),
            watch_log: Default::default(),
            watch_notice_at: None,
            next_job: 0,
            tx,
            rx,
            waker: None,
            startup,
        };
        app.rebuild_keymap();
        app
    }

    /// Called once the window can be woken from other threads: starts the first listing.
    pub fn attach(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
        self.refresh_places();
        {
            let theme = self.theme.clone();
            let (tx, waker) = (self.tx.clone(), waker.clone());
            let _ = rune::task::spawn("trailmix-icon", move || {
                let png = trailmix_icon::icon_png(&theme, 256);
                let _ = tx.send(Msg::AppIcon(png));
                waker();
            });
        }
        self.images = Some(rune::ImageCache::new(waker.clone()));
        if self.watching {
            let tx = self.tx.clone();
            let tx_ev = self.tx.clone();
            let waker = waker.clone();
            let waker_ev = waker.clone();
            match trailmix_watch::DirWatcher::with_events(
                move |dir| {
                    let _ = tx.send(Msg::DirChanged(dir));
                    waker();
                },
                move |ev| {
                    let _ = tx_ev.send(Msg::FileEvent(ev));
                    waker_ev();
                },
            ) {
                Ok(w) => self.watcher = Some(w),
                Err(e) => self.notice = Some(format!("Live updates are unavailable: {e}")),
            }
            self.sync_watches();
        }
        for fx in std::mem::take(&mut self.startup) {
            self.run(fx);
        }
        // Let `tm <path>` reach this window.
        if let Some(dir) = self.config_path.parent() {
            let (tx, waker) = (self.tx.clone(), waker.clone());
            self.instance = trailmix_instance::start(dir, move |p| {
                let _ = tx.send(Msg::OpenPath(p));
                waker();
            })
            .ok();
        }
        // Native global open hotkey: stays active while minimized or hidden in tray.
        #[cfg(not(test))]
        self.sync_global_hotkey();
        // Plugins: manifests only. No plugin code runs until one of its commands does.
        let dir = self.plugins_dir();
        self.start_plugins(&dir);
        self.sync_tray();
        if self.started_hidden {
            self.enter_background();
        }
        crate::trace_startup("attach_done");
    }

    pub fn dispatch(&mut self, cmd: Command) {
        if !matches!(cmd, Command::Undo | Command::Redo) {
            self.notice = None;
            self.info = None;
        }
        if matches!(cmd, Command::CloseTab) {
            let t = self.explorer.active();
            if self.explorer.is_pinned(t.id) {
                self.notice = Some("This tab is pinned; unpin it to close it".into());
            } else if self.explorer.tabs().len() > 1 {
                self.closed_tabs.push(t.path().to_path_buf());
                let extra = self.closed_tabs.len().saturating_sub(20);
                self.closed_tabs.drain(..extra);
            }
        }
        let view_cmd = matches!(
            cmd,
            Command::SortBy(_) | Command::SetGroup(_) | Command::ToggleGroup(_)
        );
        let cmd_copy = view_cmd.then(|| cmd.clone());
        if matches!(cmd, Command::Paste) && self.explorer.clipboard.is_none() {
            let files = system_clipboard_files();
            if !files.is_empty() {
                let dest = self.explorer.active().path().to_path_buf();
                self.drop_into(dest, &files, false);
                return;
            }
        }
        let refresh_cmd = matches!(cmd, Command::Refresh);
        for fx in self.explorer.update(cmd) {
            self.run(fx);
        }
        if refresh_cmd {
            self.sizes.invalidate(self.explorer.active().path());
            self.preview = None;
            self.refresh_places();
        }
        if let Some(c) = cmd_copy {
            self.remember_view_change(&c);
        }
        self.sync_views();
        self.sync_rename_edit();
        self.sync_watches();
    }

    /// Turns live folder updates off (tests, or a machine where watching misbehaves).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_watching(&mut self, on: bool) {
        self.watching = on;
        if !on {
            self.watcher = None;
            self.watched.clear();
            self.watched_recursive.clear();
        }
    }

    /// Watches the folders open in tabs (non-recursive) and user-chosen watch folders (recursive).
    pub(crate) fn sync_watches(&mut self) {
        let Some(w) = self.watcher.as_mut() else {
            return;
        };
        let dirs: std::collections::HashSet<PathBuf> = self
            .explorer
            .tabs()
            .iter()
            .map(|t| t.path().to_path_buf())
            .collect();
        if dirs != self.watched {
            // A folder that cannot be watched still shows; it just will not update by itself.
            w.set_dirs(&dirs);
            self.watched = dirs;
        }
        let rec: std::collections::HashSet<PathBuf> =
            self.settings.watch_folders.iter().cloned().collect();
        if rec != self.watched_recursive {
            w.set_recursive_dirs(&rec);
            self.watched_recursive = rec;
        }
    }

    pub fn set_notify_file_changes(&mut self, on: bool) {
        self.settings.notify_file_changes = on;
        self.save_settings();
    }

    pub fn toggle_watch_folder(&mut self, path: PathBuf) {
        let p = trailmix_core::places::plain(&path);
        if self.settings.watch_folders.contains(&p) {
            self.settings.watch_folders.retain(|x| x != &p);
        } else {
            self.settings.watch_folders.push(p);
        }
        self.sync_watches();
        self.save_settings();
    }

    pub fn clear_watch_log(&mut self) {
        self.watch_log.clear();
    }

    pub(crate) fn on_file_event(&mut self, ev: trailmix_watch::FileEvent) {
        if self.watch_log.front() == Some(&ev) {
            return;
        }
        let name = ev
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| ev.path.display().to_string());
        let label = ev.kind.label();
        self.watch_log.push_front(ev);
        self.watch_log.truncate(50);
        if self.settings.notify_file_changes && self.notice.is_none() {
            let ready = self
                .watch_notice_at
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(500));
            if ready {
                self.watch_notice_at = Some(std::time::Instant::now());
                self.info = Some(format!("{label}: {name}"));
            }
        }
    }

    /// Fills the rename box when a rename starts, whether the user asked for it or a listing
    /// just delivered the new folder it was waiting for.
    fn sync_rename_edit(&mut self) {
        let t = self.explorer.active();
        if t.renaming == self.rename_for {
            return;
        }
        self.rename_for = t.renaming;
        if let Some(id) = t.renaming {
            let name = t
                .visible()
                .find(|e| e.id == id)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let mut edit = TextEdit::new(&name);
            edit.anchor = 0;
            edit.focus = edit.text.len();
            self.rename_edit = edit;
            self.want_focus = Some(("rename-edit".into(), 0));
        }
    }

    /// Runs `work` off the UI thread; an `Err` becomes a status-bar message.
    #[cfg(not(test))]
    fn background(
        &mut self,
        name: &str,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn(name.to_string(), move || {
            if let Err(e) = work() {
                let _ = tx.send(Msg::Notice(e));
                if let Some(w) = waker {
                    w();
                }
            }
        });
        if let Err(e) = spawned {
            self.notice = Some(format!("Could not start a background task: {e}"));
        }
    }

    /// Hands over text that `poll` should put on the system clipboard.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard_out.take()
    }

    fn show_properties(&mut self, paths: Vec<PathBuf>) {
        if let Some(old) = self.props.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        self.props_token += 1;
        let token = self.props_token;
        let cancel = Arc::new(AtomicBool::new(false));
        let file = match paths.as_slice() {
            [one] if one.is_file() => Some(one.clone()),
            _ => None,
        };
        self.props = Some(Props {
            token,
            file,
            checksum: Checksum::Idle,
            details: Details::default(),
            cancel: cancel.clone(),
        });
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-props", move || {
            trailmix_core::props::describe(&paths, &cancel, &mut |d| {
                let _ = tx.send(Msg::Props {
                    token,
                    details: d.clone(),
                });
                if let Some(w) = &waker {
                    w();
                }
            });
        });
        if spawned.is_err() {
            self.props = None;
        }
    }

    /// Moves files to the Trash as a job (so it shows progress and can be undone).
    pub(crate) fn trash_paths(&mut self, paths: Vec<PathBuf>) {
        self.start_job(JobKind::Trash(paths));
    }

    /// Opens Properties for the selection and hashes the file straight away.
    pub fn show_checksum(&mut self) {
        let paths = self.explorer.active().selected_paths();
        if !matches!(paths.as_slice(), [one] if one.is_file()) {
            self.notice = Some("Select one file to get its checksum".into());
            return;
        }
        self.show_properties(paths);
        self.start_checksum();
    }

    /// Hashes the file in the open Properties panel on a worker; closing the panel stops it.
    pub fn start_checksum(&mut self) {
        let Some(p) = self.props.as_mut() else {
            return;
        };
        let Some(file) = p.file.clone() else {
            return;
        };
        p.checksum = Checksum::Working;
        let (token, cancel) = (p.token, p.cancel.clone());
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-checksum", move || {
            let hex = trailmix_core::checksum::sha256_hex(&file, &cancel);
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = tx.send(Msg::Checksum { token, hex });
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            p.checksum = Checksum::Failed;
        }
    }

    pub fn close_properties(&mut self) {
        if let Some(p) = self.props.take() {
            p.cancel.store(true, Ordering::Relaxed);
        }
    }

    // ---- context menu

    pub fn open_menu(&mut self, x: f32, y: f32, target: Target) {
        let mut items = self.explorer.context_menu(target);
        self.add_plugin_menu_items(&mut items, target);
        if self.explorer.clipboard.is_none() && system_clipboard_has_files() {
            for item in &mut items {
                if let trailmix_explorer::menu::MenuItem::Action {
                    action: trailmix_explorer::menu::MenuAction::Paste,
                    enabled,
                    ..
                } = item
                {
                    *enabled = true;
                }
            }
        }
        let single_file = match self.explorer.active().selected_paths().as_slice() {
            [one] if matches!(target, Target::Entry(_)) && !one.is_dir() => Some(one.clone()),
            _ => None,
        };
        let caps = trailmix_open::capabilities();
        let apps = match (&single_file, caps.list_apps) {
            (Some(p), true) => trailmix_open::candidates(p),
            _ => Vec::new(),
        };
        self.menu = Some(MenuState {
            x,
            y,
            items,
            apps,
            chooser: caps.chooser,
            sub_open: false,
            target: single_file,
            hot: None,
            opened_at: std::time::Instant::now(),
            label_scroll: Default::default(),
        });
    }

    /// Opens the menu from the keyboard, next to the top of the list.
    pub fn open_menu_at_selection(&mut self) {
        let target = match self.explorer.active().selected_paths().first() {
            Some(p) => Target::Entry(trailmix_core::EntryId::of(p)),
            None => Target::Background,
        };
        self.open_menu(120.0, 170.0, target);
        self.menu_move(1);
    }

    /// Moves the keyboard highlight to the next/previous enabled item, wrapping.
    pub fn menu_move(&mut self, delta: i32) {
        let Some(m) = self.menu.as_mut() else { return };
        let ok = |i: usize| matches!(m.items[i], MenuItem::Action { enabled: true, .. });
        let n = m.items.len() as i32;
        let mut i = m.hot.map_or(if delta > 0 { -1 } else { n }, |h| h as i32);
        for _ in 0..n {
            i = (i + delta).rem_euclid(n);
            if ok(i as usize) {
                m.hot = Some(i as usize);
                return;
            }
        }
    }

    /// Runs the highlighted item.
    pub fn menu_activate(&mut self) {
        let Some(MenuItem::Action { action, .. }) = self
            .menu
            .as_ref()
            .and_then(|m| m.hot.map(|h| m.items[h].clone()))
        else {
            return;
        };
        if action == MenuAction::OpenWith {
            self.toggle_open_with();
        } else {
            self.menu_pick(action);
        }
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    /// Mouse press: always opens (never closes), so a repeated press event can't undo it.
    pub fn show_open_with(&mut self) {
        if let Some(m) = self.menu.as_mut() {
            m.sub_open = true;
        }
    }

    pub fn toggle_open_with(&mut self) {
        if let Some(m) = self.menu.as_mut() {
            m.sub_open = !m.sub_open;
        }
    }

    /// Files arrived by drag and drop (from a pane, another app or a desktop folder): copy or
    /// move them into `dest`. Dropping onto the folder they already live in, or a folder onto
    /// itself or into its own subtree, does nothing.
    pub fn drop_into(&mut self, dest: PathBuf, files: &[PathBuf], mv: bool) {
        let sources: Vec<PathBuf> = files
            .iter()
            .filter(|f| f.parent() != Some(dest.as_path()) && !dest.starts_with(f))
            .cloned()
            .collect();
        if sources.is_empty() {
            return;
        }
        self.notice = None;
        self.info = None;
        self.run(Effect::Paste {
            sources,
            dest,
            cut: mv,
        });
        self.sync_watches();
    }

    /// F2: rename inline for one item, or open the bulk dialog for several.
    pub fn rename_selection(&mut self) {
        if self.explorer.active().selected_paths().len() > 1 {
            self.open_bulk_rename();
        } else {
            self.dispatch(Command::BeginRename);
        }
    }

    /// Shows a path someone asked for from outside (`tm <path>`): a folder opens in a new tab,
    /// a file shows its folder with the file selected. Nothing is ever run.
    pub fn open_external_path(&mut self, path: &std::path::Path) {
        self.leave_background();
        if path.as_os_str().is_empty() {
            raise_window();
            return;
        }
        let path = trailmix_core::places::plain(
            &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
        );
        let Ok(meta) = std::fs::metadata(&path) else {
            self.notice = Some(format!("{} does not exist", path.display()));
            return;
        };
        self.notice = None;
        self.show_pane(ActivePane::Files);
        raise_window();
        self.dispatch(Command::NewTab);
        if meta.is_dir() {
            self.dispatch(Command::Navigate(path));
        } else if let Some(parent) = path.parent() {
            self.dispatch(Command::Navigate(parent.to_path_buf()));
            self.explorer.queue_select(path);
        }
        self.sync_watches();
    }

    pub fn menu_pick(&mut self, action: MenuAction) {
        if action == MenuAction::Pin {
            self.menu = None;
            return self.pin_selected();
        }
        if action == MenuAction::Rename {
            self.menu = None;
            return self.rename_selection();
        }
        if let MenuAction::Plugin(i) = action {
            self.menu = None;
            if let Some(id) = self.plugin_menu.get(usize::from(i)).cloned() {
                self.plugin_trigger = (trailmix_plugin::Via::Menu, None);
                self.run_plugin_command(&id);
                self.plugin_trigger = Default::default();
            }
            return;
        }
        if action == MenuAction::Label {
            // The label choices are palette commands: show just those.
            self.open_palette();
            if let Some(p) = self.overlays.palette.as_mut() {
                p.query = TextEdit::new("Label: ");
            }
            return self.palette_refresh();
        }
        self.menu = None;
        self.notice = None;
        self.info = None;
        for fx in self.explorer.menu_action(action) {
            self.run(fx);
        }
        self.sync_rename_edit();
        self.sync_watches();
    }

    /// `Some(id)` runs that app on the file; `None` shows the system chooser.
    pub fn menu_open_with(&mut self, app_id: Option<String>) {
        let Some(path) = self.menu.take().and_then(|m| m.target) else {
            return;
        };
        // The system dialog can take a moment to appear; say so right away.
        self.info = Some(if app_id.is_some() {
            "Opening…".into()
        } else {
            "Opening the app chooser…".into()
        });
        #[cfg(not(test))]
        self.background("trailmix-open-with", move || {
            let r = match &app_id {
                Some(id) => trailmix_open::open_with(&path, id),
                None => trailmix_open::open_with_dialog(&path),
            };
            r.map_err(|e| format!("Could not open {}: {e}", path.display()))
        });
        #[cfg(test)]
        let _ = path;
    }

    fn start_job(&mut self, kind: JobKind) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let id = self.next_job;
        self.next_job += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.jobs.push(JobState {
            id,
            label: kind.label(),
            progress: Progress::default(),
            cancel: cancel.clone(),
            undo_kind: match kind {
                JobKind::Undo(_, redo) => Some(redo),
                _ => None,
            },
        });
        let (trash, tx) = (self.trash.clone(), self.tx.clone());
        let name = format!("trailmix-job-{id}");
        if let Err(e) =
            rune::task::spawn(name, move || jobs::run(id, kind, cancel, trash, tx, waker))
        {
            self.jobs.retain(|j| j.id != id);
            self.notice = Some(format!("Could not start the operation: {e}"));
        }
    }

    /// Cancels a running job. If it is waiting on a name clash, that answers "cancel" too.
    pub fn cancel_job(&mut self, id: JobId) {
        if let Some(j) = self.jobs.iter().find(|j| j.id == id) {
            j.cancel.store(true, Ordering::Relaxed);
        }
        let mut i = 0;
        while i < self.conflict_queue.len() {
            if self.conflict_queue[i].job == id {
                if let Some(c) = self.conflict_queue.remove(i) {
                    let _ = c.reply.send((Resolution::Cancel, false));
                }
            } else {
                i += 1;
            }
        }
        if self.conflict.as_ref().is_some_and(|c| c.job == id) {
            self.answer_conflict(Resolution::Cancel, false);
        }
    }

    pub fn answer_conflict(&mut self, r: Resolution, all: bool) {
        if let Some(c) = self.conflict.take() {
            let _ = c.reply.send((r, all));
        }
        if self.conflict.is_none() {
            self.conflict = self.conflict_queue.pop_front();
        }
    }

    pub(crate) fn run(&mut self, fx: Effect) {
        match fx {
            Effect::List {
                tab,
                generation,
                path,
                show_hidden,
            } => {
                if let Some(prev) = self.list_cancels.remove(&tab) {
                    prev.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                self.list_cancels.insert(tab, cancel.clone());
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
                    let result = trailmix_core::list::list_dir_cancellable(
                        &path,
                        &opts,
                        500,
                        &cancel,
                        |entries| {
                            let _ = tx.send(Msg::Chunk {
                                tab,
                                generation,
                                entries,
                                first,
                            });
                            first = false;
                            poke();
                        },
                    );
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    let _ = tx.send(match result {
                        Ok(_) => Msg::Done {
                            tab,
                            generation,
                            empty: first,
                        },
                        Err(e) => Msg::Failed {
                            tab,
                            generation,
                            error: e.to_string(),
                        },
                    });
                    poke();
                });
                if let Err(e) = spawned {
                    self.explorer.apply_error(tab, generation, e.to_string());
                }
            }
            Effect::Open(path) if trailmix_archive::is_archive(&path) => {
                if let Some(parent) = path.parent() {
                    self.record_recent(parent);
                }
                self.open_archive(path);
            }
            Effect::Open(path) => {
                if !path.is_dir()
                    && let Some(parent) = path.parent()
                {
                    self.record_recent(parent);
                }
                #[cfg(not(test))]
                self.background("trailmix-open", move || {
                    trailmix_open::open_default(&path)
                        .map_err(|e| format!("Could not open {}: {e}", path.display()))
                });
                #[cfg(test)]
                let _ = path;
            }
            Effect::CopyText(text) => {
                let n = text.lines().count();
                self.clipboard_out = Some(text);
                self.info = Some(if n == 1 {
                    "Copied path".into()
                } else {
                    format!("Copied {n} paths")
                });
            }
            Effect::Compress { sources, dest_dir } => {
                self.record_recent(&dest_dir);
                self.start_job(JobKind::Compress { sources, dest_dir })
            }
            Effect::Extract { zip } => {
                if let Some(parent) = zip.parent() {
                    self.record_recent(parent);
                }
                self.start_job(JobKind::Extract { zip })
            }
            Effect::Properties(paths) => {
                if let Some(parent) = paths.iter().find(|p| !p.is_dir()).and_then(|p| p.parent()) {
                    self.record_recent(parent);
                }
                self.show_properties(paths)
            }
            Effect::Paste { sources, dest, cut } => {
                self.record_recent(&dest);
                self.start_job(JobKind::Paste { sources, dest, cut })
            }
            Effect::Trash(paths) => {
                if let Some(parent) = paths.first().and_then(|p| p.parent()) {
                    self.record_recent(parent);
                }
                self.start_job(JobKind::Trash(paths))
            }
            Effect::BulkRename(renames) => {
                if let Some(parent) = renames.first().and_then(|(p, _)| p.parent()) {
                    self.record_recent(parent);
                }
                self.start_job(JobKind::BulkRename { renames })
            }
            Effect::NewFile { parent } => {
                self.record_recent(&parent);
                self.start_job(JobKind::NewFile { parent })
            }
            Effect::NewFolder { parent } => {
                self.record_recent(&parent);
                self.start_job(JobKind::NewFolder { parent })
            }
            Effect::Rename { path, new_name } => {
                if let Some(parent) = path.parent() {
                    self.record_recent(parent);
                }
                self.start_job(JobKind::Rename { path, new_name })
            }
            Effect::Undo => match self.undo_stack.pop() {
                Some(steps) => self.start_job(JobKind::Undo(steps, false)),
                None => self.notice = Some("Nothing to undo".into()),
            },
            Effect::Redo => match self.redo_stack.pop() {
                Some(steps) => self.start_job(JobKind::Undo(steps, true)),
                None => self.notice = Some("Nothing to redo".into()),
            },
        }
    }

    /// Drains finished work. Returns whether anything visible changed.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                Msg::Chunk {
                    tab,
                    generation,
                    entries,
                    first,
                } => self
                    .explorer
                    .apply_listing(tab, generation, entries, first, false),
                Msg::Done {
                    tab,
                    generation,
                    empty,
                } => self
                    .explorer
                    .apply_listing(tab, generation, Vec::new(), empty, true),
                Msg::Failed {
                    tab,
                    generation,
                    error,
                } => self.explorer.apply_error(tab, generation, error),
                Msg::JobProgress { job, progress } => {
                    if let Some(j) = self.jobs.iter_mut().find(|j| j.id == job) {
                        j.progress = progress;
                    }
                }
                Msg::OpenPath(p) => {
                    self.open_external_path(&p);
                    changed = true;
                }
                Msg::JobConflict(c) => {
                    // One question at a time; a second job waits for its turn in the queue.
                    if self.conflict.is_some() {
                        self.conflict_queue.push_back(c);
                    } else {
                        self.conflict = Some(c);
                    }
                }
                Msg::JobDone { job, out } => self.finish_job(job, out),
                Msg::Notice(n) => self.notice = Some(n),
                Msg::Checksum { token, hex } => {
                    if let Some(p) = self.props.as_mut().filter(|p| p.token == token) {
                        p.checksum = hex.map_or(Checksum::Failed, Checksum::Done);
                        changed = true;
                    }
                }
                Msg::Props { token, details } => {
                    if let Some(p) = self.props.as_mut().filter(|p| p.token == token) {
                        p.details = details;
                    }
                }
                Msg::FolderSize { path, size } => {
                    self.on_folder_size(path, size);
                    changed = true;
                }
                Msg::DiskScanProgress {
                    tab_id,
                    scan_id,
                    root,
                    progress,
                } => {
                    self.on_disk_scan_progress(tab_id, scan_id, root, progress);
                    changed = true;
                }
                Msg::DiskScanDone {
                    tab_id,
                    scan_id,
                    root,
                    graph,
                } => {
                    self.on_disk_scan_done(tab_id, scan_id, root, graph);
                    changed = true;
                }
                Msg::DiskDeleteDone {
                    tab_id,
                    scan_id,
                    root,
                    node_id,
                    result,
                } => {
                    self.on_disk_delete_done(tab_id, scan_id, root, node_id, result);
                    changed = true;
                }
                Msg::DupesProgress { token, p } => {
                    self.on_dupes_progress(token, p);
                    changed = true;
                }
                Msg::DupesDone { token, found } => {
                    self.on_dupes_done(token, found);
                    changed = true;
                }
                Msg::UpdateChecked {
                    release,
                    newest,
                    manual,
                } => {
                    self.on_update_checked(release, newest, manual);
                    changed = true;
                }
                Msg::UpdateDownloaded {
                    release,
                    res,
                    then_install,
                } => {
                    self.on_update_downloaded(release, res, then_install);
                    changed = true;
                }
                Msg::AppIcon(png) => {
                    let _ = rune::set_app_icon(png);
                }
                Msg::PlacesReady { drives, space } => {
                    self.drive_space_busy = false;
                    self.drive_space_at = Some(std::time::Instant::now());
                    if let Some(drives) = drives {
                        let mut v = trailmix_core::places::standard_places(&home_dir());
                        v.extend(drives);
                        self.places = v;
                    }
                    self.drive_space.extend(space);
                    changed = true;
                }
                Msg::Preview { token, content } => {
                    if let Some(p) = self.preview.as_mut().filter(|p| p.token == token) {
                        p.content = Some(content);
                        changed = true;
                    }
                }
                Msg::Plugin(e) => self.plugin_event(e),
                Msg::Connected { path, pin, error } => {
                    self.connected(path, pin, error);
                    changed = true;
                }
                Msg::PluginStaged(r) => {
                    self.plugin_staged(r);
                    changed = true;
                }
                Msg::PluginShared(r) => {
                    self.plugin_shared(r);
                    changed = true;
                }
                Msg::Archive { zip, dir, error } => {
                    self.archive_ready(zip, dir, error);
                    changed = true;
                }
                Msg::SearchBatch { token, hits } => self.search_batch(token, hits),
                Msg::SearchDone { token, end } => self.search_done(token, end),
                Msg::DirChanged(dir) => {
                    self.sizes.invalidate(&dir);
                    if self
                        .preview
                        .as_ref()
                        .is_some_and(|p| p.path == dir || p.path.parent() == Some(dir.as_path()))
                    {
                        self.preview = None;
                    }
                    self.refresh_drive_space_debounced(std::time::Duration::from_secs(2));
                    for fx in self.explorer.refresh_dirs(&[dir]) {
                        self.run(fx);
                    }
                }
                Msg::FileEvent(ev) => {
                    self.on_file_event(ev);
                    changed = true;
                }
                Msg::Quit => self.want_quit = true,
            }
        }
        self.sync_rename_edit();
        self.sync_watches();
        changed
    }

    fn finish_job(&mut self, job: JobId, out: Outcome) {
        let kind = self
            .jobs
            .iter()
            .find(|j| j.id == job)
            .and_then(|j| j.undo_kind);
        self.jobs.retain(|j| j.id != job);
        self.follow_moves(&out.undos);
        if !out.undos.is_empty() {
            match kind {
                // An undo can be redone, and a redo undone again.
                Some(false) => self.redo_stack.push(out.undos),
                Some(true) => self.undo_stack.push(out.undos),
                // A new action ends the redo history.
                None => {
                    self.redo_stack.clear();
                    self.undo_stack.push(out.undos);
                }
            }
            let extra = self.undo_stack.len().saturating_sub(50);
            self.undo_stack.drain(..extra);
        }
        self.notice = out.error;
        self.info = out.info;
        self.refresh_drive_space_debounced(std::time::Duration::ZERO);
        for fx in self.explorer.refresh_dirs(&out.dirs) {
            self.run(fx);
        }
        if let Some(path) = out.reveal {
            self.dispatch(Command::RevealAndRename(path));
        } else if let Some(path) = out.select {
            self.dispatch(Command::RevealAndSelect(path));
        }
    }

    /// Starts or removes the system tray icon to match `settings.keep_in_background` (or `--background`).
    pub fn sync_tray(&mut self) {
        if !self.settings.keep_in_background && !self.started_hidden {
            self.tray = None;
            return;
        }
        if self.tray.is_some() {
            return;
        }
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let tx = self.tx.clone();
        match trailmix_material::start_tray(move |action| {
            let msg = match action {
                trailmix_material::TrayAction::Open => Msg::OpenPath(PathBuf::new()),
                trailmix_material::TrayAction::Quit => Msg::Quit,
            };
            let _ = tx.send(msg);
            waker();
        }) {
            Ok(h) => self.tray = Some(h),
            Err(e) => self.notice = Some(format!("System tray unavailable: {e}")),
        }
    }

    /// Turns auto-start on login on or off via the OS per-user Run key.
    pub fn set_auto_start(&mut self, on: bool) {
        match trailmix_material::autostart::set_enabled(on, self.settings.start_in_background) {
            Ok(()) => {
                self.settings.auto_start = on;
                self.save_settings();
            }
            Err(e) => self.notice = Some(e),
        }
    }

    /// Re-registers the native global open hotkey to match `settings.global_hotkey`.
    pub fn sync_global_hotkey(&mut self) {
        self.hotkey = None;
        self.hotkey_error = None;
        let raw = self.settings.global_hotkey.trim().to_string();
        if raw.is_empty() {
            return;
        }
        let chord = match trailmix_commands::Chord::parse(&raw) {
            Ok(c) => c,
            Err(e) => {
                self.hotkey_error = Some(e);
                return;
            }
        };
        #[cfg(not(test))]
        if let Some(waker) = self.waker.clone() {
            let tx = self.tx.clone();
            let display = chord.display(crate::commands::is_mac());
            match trailmix_material::register_hotkey(
                chord.primary,
                chord.alt,
                chord.shift,
                &chord.key,
                display,
                move || {
                    let _ = tx.send(Msg::OpenPath(PathBuf::new()));
                    waker();
                },
            ) {
                Ok(h) => self.hotkey = Some(h),
                Err(e) => {
                    self.hotkey_error = Some(e.clone());
                    if self.notice.is_none() {
                        self.notice = Some(e);
                    }
                }
            }
        }
        #[cfg(test)]
        let _ = chord;
    }

    /// Updates whether login auto-start passes `--background` (updating the Run key if active).
    pub fn set_start_in_background(&mut self, on: bool) {
        self.settings.start_in_background = on;
        if self.settings.auto_start
            && let Err(e) = trailmix_material::autostart::set_enabled(true, on)
        {
            self.notice = Some(e);
        }
        self.save_settings();
    }

    /// Sheds caches, WebView processes, watchers, and OS working-set pages while hidden in tray.
    pub fn enter_background(&mut self) {
        let snap = self.session_snapshot();
        let _ = snap.save(&self.session_file());
        self.last_session = Some(snap);
        for i in 0..self.web_tabs.len() {
            self.hibernate_web_tab(i);
        }
        self.webview_visible = false;
        trailmix_webview::release_environment();
        for da in &mut self.disk_analyzers {
            if let Some(cancel) = da.cancel.take() {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            da.scanning = false;
            da.graph = None;
        }
        if let Some(d) = self.dupes.take() {
            d.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.preview = None;
        self.column_cells.clear();
        self.column_asked.clear();
        self.sizes.clear();
        self.images = None;
        self.watcher = None;
        self.watched.clear();
        self.watched_recursive.clear();
        self.watch_log.clear();
        trailmix_material::perf::set_hud(0, false, trailmix_material::perf::HudConfig::default());
        if let Some(h) = &self.plugins {
            h.unload_all();
        }
        self.in_background = true;
        self.startup_trim_at = None;
        trailmix_material::trim_working_set();
    }

    /// Restores watcher, image cache, HUD, and fresh folder listing when waking from tray.
    pub fn leave_background(&mut self) {
        if !self.in_background {
            return;
        }
        self.in_background = false;
        if let Some(waker) = self.waker.clone() {
            self.images = Some(rune::ImageCache::new(waker.clone()));
            if self.watching && self.watcher.is_none() {
                let tx = self.tx.clone();
                let tx_ev = self.tx.clone();
                let waker_ev = waker.clone();
                if let Ok(w) = trailmix_watch::DirWatcher::with_events(
                    move |dir| {
                        let _ = tx.send(Msg::DirChanged(dir));
                        waker();
                    },
                    move |ev| {
                        let _ = tx_ev.send(Msg::FileEvent(ev));
                        waker_ev();
                    },
                ) {
                    self.watcher = Some(w);
                }
                self.sync_watches();
            }
        }
        if self.settings.perf_overlay {
            self.sync_native_perf_hud();
        }
        if let ActivePane::DiskAnalyzer(id) = self.active_pane
            && self
                .disk_analyzer_by_id(id)
                .is_some_and(|da| da.graph.is_none() && !da.scanning)
        {
            self.rescan_disk_analyzer(id);
        }
        self.dispatch(Command::Refresh);
    }

    /// Gives the window, taskbar and Dock an icon in the current theme's colours.
    pub fn apply_icon(&self) {
        apply_icon(&self.theme);
    }

    /// True when a list scrolled since the scroll bars were last drawn, so the view needs a
    /// rebuild to move the thumbs.
    pub fn scroll_moved(&mut self) -> bool {
        let now = [self.scroll_pos[0].get(), self.scroll_pos[1].get()];
        let moved = now != self.scroll_drawn;
        self.scroll_drawn = now;
        moved
    }

    pub fn toggle_theme(&mut self) {
        let next = if self.theme.dark {
            Theme::light()
        } else {
            Theme::dark()
        };
        self.settings.theme = next.id.clone();
        self.theme = next;
        self.apply_icon();
        self.refresh_material();
        self.push_theme_to_plugins();
        // Failing to persist must never break the UI.
        let _ = self.settings.save(&self.config_path);
    }

    pub fn active_webview_mut(&mut self) -> Option<&mut trailmix_webview::WebViewHost> {
        self.web_tabs
            .get_mut(self.web_active)
            .and_then(|t| t.host.as_mut())
    }

    fn suspend_web_tab(&mut self, idx: usize) {
        if let Some(tab) = self.web_tabs.get_mut(idx)
            && let Some(host) = tab.host.as_mut()
        {
            let _ = host.suspend();
        }
        // Only trim the shared WebView2 browser process tree when EVERY live tab is suspended
        // and silent, so switching between active or audio-playing tabs never pages them out.
        let any_active = self.web_tabs.iter().any(|t| {
            t.host
                .as_ref()
                .is_some_and(|h| !h.is_suspended() || h.is_playing_audio())
        });
        if !any_active && let Some(host) = self.web_tabs.get(idx).and_then(|t| t.host.as_ref()) {
            host.trim_browser_working_set();
        }
    }

    /// Tier 3 smart hibernation: snapshot scroll/video position, then destroy the WebView2
    /// controller to free its renderer and GPU buffers completely (~0 MB).
    pub fn hibernate_web_tab(&mut self, idx: usize) {
        let Some(tab) = self.web_tabs.get_mut(idx) else {
            return;
        };
        let Some(mut host) = tab.host.take() else {
            return;
        };
        let snap = host.capture_snapshot();
        tab.snapshot = Some(snap);
        host.close();
        self.info = Some(format!("Hibernated {}", tab.title));
    }

    fn webview_data_dir(&self) -> PathBuf {
        self.config_path.with_file_name("webview-data")
    }

    fn ensure_active_web_tab_loaded(&mut self) {
        let Some((url, snap)) = self
            .web_tabs
            .get_mut(self.web_active)
            .and_then(|t| t.host.is_none().then(|| (t.url.clone(), t.snapshot.take())))
        else {
            return;
        };
        let data_dir = self.webview_data_dir();
        let cfg = match trailmix_webview::WebViewConfig::new(&data_dir, &url) {
            Ok(c) => c,
            Err(e) => {
                self.notice = Some(format!("WebView blocked: {e}"));
                return;
            }
        };
        match trailmix_webview::WebViewHost::open(cfg) {
            Ok(mut host) => {
                if let Some(s) = snap {
                    host.restore_snapshot(&s);
                }
                let b = self.webview_bounds.get();
                if b.width > 0 && b.height > 0 {
                    host.set_bounds_if_changed(b);
                }
                if let Some(tab) = self.web_tabs.get_mut(self.web_active) {
                    tab.host = Some(host);
                    tab.last_active_at = std::time::Instant::now();
                }
                self.webview_url = TextEdit::new(&url);
            }
            Err(e) => self.notice = Some(format!("WebView failed: {e}")),
        }
    }

    pub fn has_web_plugin(&self) -> bool {
        !self.web_tabs.is_empty() || self.plugins.as_ref().is_some_and(|h| h.owns("web.open"))
    }

    /// Switches the active main-window pane, suspending WebView whenever leaving `Web`.
    pub fn show_pane(&mut self, pane: ActivePane) {
        if pane == ActivePane::Web {
            self.active_pane = ActivePane::Web;
            self.webview_visible = true;
            self.ensure_active_web_tab_loaded();
            let b = self.webview_bounds.get();
            if let Some(tab) = self.web_tabs.get_mut(self.web_active) {
                tab.last_active_at = std::time::Instant::now();
                if let Some(host) = tab.host.as_mut() {
                    let _ = host.resume();
                    if b.width > 0 && b.height > 0 {
                        host.set_bounds_if_changed(b);
                    }
                }
                self.webview_url = TextEdit::new(&tab.url);
            }
        } else {
            if self.webview_visible {
                self.webview_visible = false;
                self.suspend_web_tab(self.web_active);
            }
            self.active_pane = pane;
            if let ActivePane::DiskAnalyzer(id) = pane
                && self
                    .disk_analyzer_by_id(id)
                    .is_some_and(|da| da.graph.is_none() && !da.scanning)
            {
                self.rescan_disk_analyzer(id);
            }
        }
    }

    pub fn open_web_tab(&mut self, url: &str) {
        let data_dir = self.webview_data_dir();
        let cfg = match trailmix_webview::WebViewConfig::new(&data_dir, url) {
            Ok(c) => c,
            Err(e) => {
                self.notice = Some(format!("WebView blocked: {e}"));
                return;
            }
        };
        if !self.web_tabs.is_empty() {
            self.suspend_web_tab(self.web_active);
        }
        match trailmix_webview::WebViewHost::open(cfg) {
            Ok(mut host) => {
                let current = host.current_url().to_string();
                let b = self.webview_bounds.get();
                if b.width > 0 && b.height > 0 {
                    host.set_bounds_if_changed(b);
                }
                let id = self.next_web_tab;
                self.next_web_tab += 1;
                self.web_tabs.push(WebTab {
                    id,
                    title: web_tab_title(&current),
                    url: current.clone(),
                    host: Some(host),
                    snapshot: None,
                    last_active_at: std::time::Instant::now(),
                });
                self.web_active = self.web_tabs.len() - 1;
                self.active_pane = ActivePane::Web;
                self.webview_visible = true;
                self.webview_url = TextEdit::new(&current);
                self.info = Some(format!("WebView opened: {current}"));
            }
            Err(e) => self.notice = Some(format!("WebView failed: {e}")),
        }
    }

    pub fn activate_web_tab(&mut self, idx: usize) {
        if idx >= self.web_tabs.len() {
            return;
        }
        if self.web_active != idx {
            self.suspend_web_tab(self.web_active);
        }
        self.web_active = idx;
        self.active_pane = ActivePane::Web;
        self.webview_visible = true;
        self.ensure_active_web_tab_loaded();
        let b = self.webview_bounds.get();
        if let Some(tab) = self.web_tabs.get_mut(self.web_active) {
            tab.last_active_at = std::time::Instant::now();
            if let Some(host) = tab.host.as_mut() {
                let _ = host.resume();
                if b.width > 0 && b.height > 0 {
                    host.set_bounds_if_changed(b);
                }
            }
            self.webview_url = TextEdit::new(&tab.url);
        }
    }

    pub fn close_web_tab(&mut self, idx: usize) {
        if idx >= self.web_tabs.len() {
            return;
        }
        let mut removed = self.web_tabs.remove(idx);
        if let Some(mut host) = removed.host.take() {
            host.close();
        }
        if self.web_tabs.is_empty() {
            self.web_active = 0;
            self.webview_visible = false;
            if self.active_pane == ActivePane::Web {
                self.active_pane = ActivePane::Files;
            }
            trailmix_webview::release_environment();
            if !self.settings.web_persist_history {
                trailmix_webview::clear_browsing_data(&self.webview_data_dir());
            }
            self.info = Some("WebView closed".into());
            return;
        }
        if idx < self.web_active {
            self.web_active -= 1;
        }
        if self.web_active >= self.web_tabs.len() {
            self.web_active = self.web_tabs.len() - 1;
        }
        if self.webview_visible {
            self.ensure_active_web_tab_loaded();
            let b = self.webview_bounds.get();
            if let Some(tab) = self.web_tabs.get_mut(self.web_active) {
                if let Some(host) = tab.host.as_mut() {
                    let _ = host.resume();
                    if b.width > 0 && b.height > 0 {
                        host.set_bounds_if_changed(b);
                    }
                }
                self.webview_url = TextEdit::new(&tab.url);
            }
        }
    }

    pub fn toggle_webview(&mut self) {
        if self.active_pane == ActivePane::Web {
            self.show_pane(ActivePane::Files);
        } else if !self.web_tabs.is_empty() {
            self.show_pane(ActivePane::Web);
        } else {
            self.run_plugin_command("web.open");
        }
    }

    pub fn close_webview(&mut self) {
        self.close_web_tab(self.web_active);
    }

    #[cfg_attr(windows, allow(dead_code))]
    pub fn perf_label(&self) -> String {
        let mut parts = Vec::new();
        if self.settings.perf_show_cpu {
            parts.push(format!("CPU {:4.1}%", self.perf_sample.cpu_pct));
        }
        if self.settings.perf_show_gpu {
            match self.perf_sample.gpu_mb {
                Some(mb) => parts.push(format!("GPU {:.0} MB", mb)),
                None => parts.push("GPU N/A".into()),
            }
        }
        if self.settings.perf_show_mem {
            parts.push(format!("RAM {:.0} MB", self.perf_sample.mem_mb));
        }
        if parts.is_empty() {
            "No metrics".into()
        } else {
            parts.join(" · ")
        }
    }

    pub fn sync_native_perf_hud(&self) {
        trailmix_material::perf::set_hud(
            trailmix_webview::owner_hwnd() as isize,
            self.settings.perf_overlay,
            trailmix_material::perf::HudConfig {
                show_cpu: self.settings.perf_show_cpu,
                show_gpu: self.settings.perf_show_gpu,
                show_mem: self.settings.perf_show_mem,
                interval_ms: self.settings.perf_interval_ms,
                dark: self.theme.dark,
            },
        );
    }

    pub fn tick_perf(&mut self, now: f64) -> bool {
        if !self.settings.perf_overlay {
            return false;
        }
        let interval = f64::from(self.settings.perf_interval_ms.clamp(250, 5000)) / 1000.0;
        let force = self.perf_last_at == 0.0;
        if force || now - self.perf_last_at >= interval {
            self.perf_last_at = now;
            #[cfg(windows)]
            {
                // The native Windows HUD refreshes itself on its own WM_TIMER; only push an
                // immediate update when explicitly forced (e.g. after post-startup RAM trim).
                if force {
                    #[cfg(not(test))]
                    self.sync_native_perf_hud();
                }
                return false;
            }
            #[cfg(not(windows))]
            {
                let sampler = self
                    .perf_sampler
                    .get_or_insert_with(trailmix_material::perf::Sampler::new);
                self.perf_sample = sampler.sample();
                return true;
            }
        }
        false
    }

    pub fn set_perf_overlay(&mut self, on: bool) {
        self.settings.perf_overlay = on;
        if on {
            #[cfg(not(windows))]
            {
                let sampler = self
                    .perf_sampler
                    .get_or_insert_with(trailmix_material::perf::Sampler::new);
                self.perf_sample = sampler.sample();
            }
            self.perf_last_at = 0.0;
        }
        self.sync_native_perf_hud();
        self.save_settings();
    }

    pub fn col_width(&self, id: &str, default: f32) -> f32 {
        self.settings
            .column_widths
            .get(id)
            .copied()
            .unwrap_or(default)
            .clamp(56.0, 420.0)
    }

    pub fn set_col_width(&mut self, id: String, w: f32) {
        self.settings.column_widths.insert(id, w.clamp(56.0, 420.0));
    }

    pub fn step_perf_interval(&mut self, delta: i32) {
        let v = ((self.settings.perf_interval_ms as i32) + delta).clamp(250, 5000);
        self.settings.perf_interval_ms = v as u32;
        self.sync_native_perf_hud();
        self.save_settings();
    }

    /// Records the final folder where the user stopped to perform a file operation.
    /// Never called for folder navigation or directory listings.
    pub fn record_recent(&mut self, dir: &std::path::Path) {
        let limit = self.settings.recents_limit;
        if limit == 0 || dir.as_os_str().is_empty() {
            return;
        }
        let path = trailmix_core::places::plain(dir);
        self.recents.retain(|p| p != &path);
        self.recents.insert(0, path);
        self.recents.truncate(limit.min(50));
    }

    pub fn remove_recent(&mut self, path: &std::path::Path) {
        let before = self.recents.len();
        self.recents.retain(|p| p != path);
        if self.recents.len() != before {
            self.save_recents_now();
        }
    }

    pub fn clear_recents(&mut self) {
        if !self.recents.is_empty() {
            self.recents.clear();
            self.save_recents_now();
            self.info = Some("Cleared recent folders".into());
        }
    }

    pub fn step_recents_limit(&mut self, delta: i32) {
        let v = ((self.settings.recents_limit as i32) + delta).clamp(0, 50) as usize;
        self.settings.recents_limit = v;
        if self.recents.len() > v {
            self.recents.truncate(v);
            self.save_recents_now();
        }
        self.save_settings();
    }

    fn save_recents_now(&mut self) {
        let snap = self.session_snapshot();
        let _ = snap.save(&self.session_file());
        self.last_session = Some(snap);
    }

    pub fn sync_webview(&mut self) -> bool {
        // Tier 3 auto-hibernation: unload background tabs idle for 5+ minutes.
        let idle_limit = std::time::Duration::from_secs(300);
        let to_hibernate: Vec<usize> = self
            .web_tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                let is_active = self.webview_visible && *i == self.web_active;
                !is_active
                    && t.host.as_ref().is_some_and(|h| !h.is_playing_audio())
                    && t.last_active_at.elapsed() >= idle_limit
            })
            .map(|(i, _)| i)
            .collect();
        for idx in to_hibernate {
            self.hibernate_web_tab(idx);
        }
        if !self.webview_visible {
            return false;
        }
        let b = self.webview_bounds.get();
        let Some(tab) = self.web_tabs.get_mut(self.web_active) else {
            return false;
        };
        let Some(host) = tab.host.as_mut() else {
            return false;
        };
        if b.width > 0 && b.height > 0 {
            host.set_bounds_if_changed(b);
        }
        if let Some(url) = host.poll_url() {
            tab.url = url.clone();
            tab.title = web_tab_title(&url);
            self.webview_url = TextEdit::new(&url);
            return true;
        }
        false
    }

    pub fn begin_address_edit(&mut self) {
        self.address = TextEdit::new(self.explorer.active().path().to_string_lossy().as_ref());
        self.editing_address = true;
        self.want_focus = Some(("address-edit".into(), 0));
    }

    pub fn commit_address_edit(&mut self) {
        self.editing_address = false;
        let text = self.address.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.connect_to(&text);
    }
}

impl App {
    pub fn reopen_closed_tab(&mut self) {
        match self.closed_tabs.pop() {
            Some(p) => {
                self.dispatch(Command::NewTab);
                self.dispatch(Command::Navigate(p));
            }
            None => self.notice = Some("No closed tab to reopen".into()),
        }
    }

    pub fn toggle_pin_active_tab(&mut self) {
        let id = self.explorer.active().id;
        self.explorer.toggle_pin(id);
    }

    /// Drag of a tab: crossing half a tab width in either direction swaps it with its
    /// neighbour (the tab stays under the pointer).
    pub fn drag_tab(&mut self, id: TabId, phase: rune::Phase, dx: f32, pointer: [f32; 2]) {
        const STEP: f32 = 120.0;
        let [w, h] = self.win_size.get();
        let outside =
            w > 0.0 && (pointer[0] < 0.0 || pointer[1] < 0.0 || pointer[0] > w || pointer[1] > h);
        match phase {
            rune::Phase::Down => self.tab_drag = 0.0,
            // Released outside the window: the tab leaves for a window of its own. Over the
            // window it is never pulled out, only reordered.
            rune::Phase::Up => {
                self.tab_ghost = None;
                if outside {
                    self.tear_off(id);
                }
            }
            _ => {
                let Some(i) = self.explorer.tabs().iter().position(|t| t.id == id) else {
                    return;
                };
                let title = self
                    .explorer
                    .tabs()
                    .get(i)
                    .map(|t| {
                        t.path().file_name().map_or_else(
                            || t.path().display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        )
                    })
                    .unwrap_or_default();
                self.tab_ghost = Some((title, pointer[0], pointer[1], outside));
                let moved = dx - self.tab_drag;
                if moved > STEP / 2.0 && i + 1 < self.explorer.tabs().len() {
                    self.explorer.move_tab(i, i + 1);
                    self.tab_drag += STEP;
                } else if moved < -STEP / 2.0 && i > 0 {
                    self.explorer.move_tab(i, i - 1);
                    self.tab_drag -= STEP;
                }
            }
        }
    }

    /// Moves a tab into a new window: another Trailmix process opens its folder and the tab
    /// closes here (the last tab, and pinned ones, stay).
    pub fn tear_off(&mut self, id: TabId) {
        if self.explorer.tabs().len() < 2 || self.explorer.is_pinned(id) {
            return;
        }
        let Some(i) = self.explorer.tabs().iter().position(|t| t.id == id) else {
            return;
        };
        let path = self.explorer.tabs()[i].path().to_path_buf();
        let started = match &self.new_window {
            Some(f) => {
                f(&path);
                true
            }
            None => std::env::current_exe()
                .and_then(|exe| {
                    std::process::Command::new(exe)
                        .arg("--new-window")
                        .arg(&path)
                        .spawn()
                })
                .is_ok(),
        };
        if !started {
            self.notice = Some("Could not open a new window".into());
            return;
        }
        self.explorer.set_active(i);
        self.dispatch(Command::CloseTab);
    }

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
        if let Some(Effect::List {
            tab,
            generation,
            path,
            show_hidden,
        }) = fx.into_iter().next()
        {
            let mut first = true;
            let res = list_dir(&path, &ListOptions { show_hidden }, 500, |entries| {
                self.explorer
                    .apply_listing(tab, generation, entries, first, false);
                first = false;
            });
            match res {
                Ok(_) => self
                    .explorer
                    .apply_listing(tab, generation, Vec::new(), first, true),
                Err(e) => self.explorer.apply_error(tab, generation, e.to_string()),
            }
        }
    }
}

impl App {
    /// A fake in-flight copy with a name clash, for screenshots.
    pub fn show_demo_job(&mut self) {
        let existing = self.explorer.active().path().join("report-2024.pdf");
        let (reply, _answer) = std::sync::mpsc::channel();
        self.conflict = Some(PendingConflict {
            job: 0,
            existing,
            dirs: false,
            reply,
        });
        self.jobs.push(JobState {
            id: 0,
            label: "Copying 3 items".into(),
            progress: Progress {
                bytes_done: 18 << 20,
                bytes_total: 52 << 20,
                ..Default::default()
            },
            cancel: Arc::new(AtomicBool::new(false)),
            undo_kind: None,
        });
        self.notice = Some("Could not delete todo.txt: permission denied".into());
    }
}

/// A folder with a mix of files for screenshots.
pub fn demo_dir() -> PathBuf {
    // Unique per call so tests running in parallel never delete each other's folder.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir()
        .join(format!("trailmix-demo-{}-{n}", std::process::id()))
        .join("Projects");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    for sub in ["notes", "photos", "src", "target"] {
        let _ = std::fs::create_dir(d.join(sub));
    }
    for (name, kb) in [
        ("README.md", 4),
        ("Cargo.toml", 1),
        ("report-2024.pdf", 2300),
        ("budget.xlsx", 88),
        ("holiday.mp4", 51200),
        ("todo.txt", 1),
    ] {
        let _ = std::fs::write(d.join(name), vec![b'x'; kb * 1024]);
    }
    d
}

/// Sets the app icon from `theme` (a no-op where the platform has no such thing, and headless).
pub fn apply_icon(theme: &Theme) {
    let _ = rune::set_app_icon(trailmix_icon::icon_png(theme, 256));
}

thread_local! {
    static RAISE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

/// Registers how to bring the window to the front (set once at startup, UI thread).
pub fn set_raise(f: impl Fn() + 'static) {
    RAISE.with(|r| *r.borrow_mut() = Some(Box::new(f)));
}

fn raise_window() {
    RAISE.with(|r| {
        if let Some(f) = r.borrow().as_ref() {
            f();
        }
    });
}

impl App {
    fn session_file(&self) -> PathBuf {
        self.config_path.with_file_name("session.toml")
    }

    pub fn session_snapshot(&self) -> trailmix_settings::session::Session {
        let w = self.win_size.get();
        let tabs = self.explorer.tabs();
        trailmix_settings::session::Session {
            window: if w[0] > 0.0 { w } else { [1000.0, 640.0] },
            tabs: tabs.iter().map(|t| t.path().to_path_buf()).collect(),
            active: self.explorer.active_index(),
            partner: self.explorer.partner_index(),
            pinned: (0..tabs.len())
                .filter(|&i| self.explorer.is_pinned(tabs[i].id))
                .collect(),
            split_ratio: self.split_ratio,
            web_tabs: if self.settings.web_persist_tabs {
                self.web_tabs.iter().map(|t| t.url.clone()).collect()
            } else {
                Vec::new()
            },
            web_active: self.web_active,
            recents: self.recents.clone(),
        }
        .sane()
    }

    /// Opens the tabs of a previous session after the first (which `new` already shows).
    pub fn restore_session(&mut self, s: &trailmix_settings::session::Session) {
        self.split_ratio = s.split_ratio;
        if self.settings.web_persist_tabs && !s.web_tabs.is_empty() {
            for url in &s.web_tabs {
                if let Ok(valid) = trailmix_webview::policy::validate_url(url) {
                    let id = self.next_web_tab;
                    self.next_web_tab += 1;
                    self.web_tabs.push(WebTab {
                        id,
                        title: web_tab_title(&valid),
                        url: valid,
                        host: None,
                        snapshot: None,
                        last_active_at: std::time::Instant::now(),
                    });
                }
            }
            if !self.web_tabs.is_empty() {
                self.web_active = s.web_active.min(self.web_tabs.len() - 1);
            }
        }
        // Folders that vanished are skipped; indices follow the surviving tabs.
        let alive: Vec<usize> = (0..s.tabs.len()).filter(|&i| s.tabs[i].is_dir()).collect();
        let pos = |old: usize| alive.iter().position(|&i| i == old);
        if alive.is_empty() {
            return;
        }
        if alive.len() >= 2 {
            let rest: Vec<PathBuf> = alive[1..].iter().map(|&i| s.tabs[i].clone()).collect();
            let fx = self.explorer.restore_tabs(
                &rest,
                pos(s.active).unwrap_or(0),
                s.partner.and_then(pos),
            );
            self.startup.extend(fx);
        }
        let pinned: Vec<usize> = s.pinned.iter().filter_map(|&i| pos(i)).collect();
        self.explorer.set_pinned(&pinned);
    }

    /// Saves the window layout when it changed, at most about once a second.
    pub fn save_session(&mut self, now: f64) {
        if now - self.session_saved_at < 1.0 {
            return;
        }
        self.session_saved_at = now;
        let snap = self.session_snapshot();
        if self.last_session.as_ref() == Some(&snap) {
            return;
        }
        let _ = snap.save(&self.session_file());
        self.last_session = Some(snap);
    }
}
