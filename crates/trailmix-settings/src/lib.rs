//! Global settings: a versioned TOML file with defaults, migration and atomic writes.
//! A missing or corrupt file never stops the app: it falls back to defaults.

pub mod session;
pub mod tags;
pub mod views;
pub mod workspaces;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const CURRENT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Id of the active theme (see `trailmix-theme`).
    pub theme: String,
    pub show_hidden_files: bool,
    /// The preview pane beside the list (off by default).
    pub show_preview: bool,
    /// Measure folders in the background and show their size in the Size column.
    pub show_folder_sizes: bool,
    /// Its width in points; the user drags the divider to change it.
    pub preview_width: f32,
    /// Sidebar width in points (dragged by its edge).
    pub sidebar_width: f32,
    /// How folders are sorted unless a folder has its own choice: `name`, `size`, `modified`
    /// or `kind`.
    pub default_sort: String,
    pub default_sort_desc: bool,
    /// How folders are grouped unless a folder has its own choice: `none`, `kind`, `modified`,
    /// `size` or `name`.
    pub default_group: String,
    /// `"list"` or `"grid"`: how folders show their files unless they have their own choice.
    pub default_view: String,
    /// Speed of animations: 1 is the framework's pace, higher is faster, 0 turns them off.
    pub animation_speed: f32,
    /// Glass look: translucent blurred panels over a soft colour wash (off by default).
    pub glass: bool,
    /// System window material, applied at the next start: none, mica, mica-alt, acrylic (Windows 11)
    /// or blur (Wayland). Falls back to a plain window where the system cannot do it.
    pub window_material: String,
    /// How much of the theme's glass opacity surfaces keep while they let the window behind
    /// show (percent, 20–100): lower shows more of the material.
    pub surface_opacity: u8,
    /// How strong the tint over a Windows 10 blur/acrylic is (percent, 0–150).
    pub tint_strength: u8,
    /// Tint the Size and Modified cells in three steps so big and recent files stand out.
    pub color_code_rows: bool,
    /// Look for a newer release on GitHub a few seconds after start.
    pub check_updates: bool,
    /// Also offer the automatic builds of `main` (pre-releases), not only tagged releases.
    pub update_prereleases: bool,
    /// Seconds between automatic update checks after the first one at start (0 = only at
    /// start). A random extra wait of up to 10% (in milliseconds) is added after each one.
    pub update_interval_secs: u32,
    /// The newest release-notes section the user has seen (sections have their own numbers).
    pub last_seen_notes: u32,
    /// Download and verify a found update in the background, so Install is instant.
    pub auto_download_updates: bool,
    /// The sidebar with Places, drives and pinned folders (on by default).
    pub show_sidebar: bool,
    /// Show the lightweight floating CPU / GPU / Memory overlay.
    pub perf_overlay: bool,
    pub perf_show_cpu: bool,
    pub perf_show_gpu: bool,
    pub perf_show_mem: bool,
    /// Milliseconds between performance overlay samples (250–5000).
    pub perf_interval_ms: u32,
    /// Restore open WebView browser tabs (hibernated) on restart.
    pub web_persist_tabs: bool,
    /// Keep WebView browsing data/history between sessions (off clears it on close).
    pub web_persist_history: bool,
    /// Hide to the system tray and trim memory when closing the window instead of quitting.
    pub keep_in_background: bool,
    /// Start Trailmix automatically when logging into Windows.
    pub auto_start: bool,
    /// When auto-started on login (`--background`), start hidden in the tray.
    pub start_in_background: bool,
    /// Reopen the previous session's tabs on startup instead of opening Home.
    pub restore_session: bool,
    /// Global shortcut that opens or raises Trailmix (e.g. `"Ctrl+Alt+E"`, or `""` to disable).
    pub global_hotkey: String,
    /// Tab bar placement: `"top"`, `"bottom"`, `"left"`, or `"right"`.
    pub tab_bar_position: String,
    /// Tab bar visibility: `"always"`, `"multiple"`, or `"hidden"`.
    pub tab_bar_visibility: String,
    /// Tab bar thickness: `"compact"`, `"normal"`, or `"large"`.
    pub tab_bar_size: String,
    /// Maximum number of recent folders kept in the sidebar (0 turns Recents off).
    pub recents_limit: usize,
    /// Show rate-limited status notices when non-system files change in watched folders.
    pub notify_file_changes: bool,
    /// User-chosen folders to watch recursively for file-change notifications.
    pub watch_folders: Vec<PathBuf>,
    /// Folders the user pinned to the sidebar.
    pub favorites: Vec<PathBuf>,
    /// Plugin ids the user has switched off.
    pub disabled_plugins: Vec<String>,
    /// Plugin columns (ids like `size-tools.ratio`) the user turned on in the file list.
    pub shown_columns: Vec<String>,
    /// Resized column widths in points (`"size"`, `"modified"`, or plugin column id).
    #[serde(default)]
    pub column_widths: BTreeMap<String, f32>,
    /// GitHub repo/URL each installed plugin came from (plugin id -> source).
    #[serde(default)]
    pub plugin_sources: BTreeMap<String, String>,
    /// Shortcut changes: command id -> chords (replaces that command's defaults; empty = none).
    pub keybindings: BTreeMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: CURRENT_VERSION,
            theme: "trailmix-dark".into(),
            show_hidden_files: false,
            show_preview: false,
            show_folder_sizes: false,
            check_updates: true,
            update_prereleases: true,
            update_interval_secs: 6 * 3600,
            last_seen_notes: 0,
            auto_download_updates: false,
            preview_width: 320.0,
            sidebar_width: 176.0,
            default_sort: "name".into(),
            default_sort_desc: false,
            default_group: "none".into(),
            default_view: "list".into(),
            animation_speed: 2.0,
            glass: false,
            window_material: "none".into(),
            surface_opacity: 72,
            tint_strength: 100,
            color_code_rows: true,
            show_sidebar: true,
            perf_overlay: false,
            perf_show_cpu: true,
            perf_show_gpu: true,
            perf_show_mem: true,
            perf_interval_ms: 1000,
            web_persist_tabs: true,
            web_persist_history: true,
            keep_in_background: false,
            auto_start: false,
            start_in_background: true,
            restore_session: true,
            global_hotkey: "Ctrl+Alt+E".into(),
            tab_bar_position: "top".into(),
            tab_bar_visibility: "always".into(),
            tab_bar_size: "normal".into(),
            recents_limit: 8,
            notify_file_changes: true,
            watch_folders: Vec::new(),
            favorites: Vec::new(),
            disabled_plugins: Vec::new(),
            shown_columns: Vec::new(),
            column_widths: BTreeMap::new(),
            plugin_sources: BTreeMap::new(),
            keybindings: BTreeMap::new(),
        }
    }
}

#[derive(Debug)]
pub enum LoadOutcome {
    Loaded(Settings),
    /// No file yet: defaults were used.
    Missing(Settings),
    /// The file could not be read or parsed: defaults were used and the reason is kept.
    Recovered(Settings, String),
}

impl LoadOutcome {
    pub fn settings(self) -> Settings {
        match self {
            LoadOutcome::Loaded(s) | LoadOutcome::Missing(s) | LoadOutcome::Recovered(s, _) => s,
        }
    }
}

impl Settings {
    /// Brings an older file up to `CURRENT_VERSION`. Files from a newer app are kept as-is.
    pub fn migrate(mut self) -> Settings {
        // Future: `if self.version < 2 { ... }` steps go here, one per version.
        if self.version < CURRENT_VERSION {
            self.version = CURRENT_VERSION;
        }
        self
    }

    pub fn parse(src: &str) -> Result<Settings, String> {
        toml::from_str::<Settings>(src)
            .map(Settings::migrate)
            .map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> LoadOutcome {
        match std::fs::read_to_string(path) {
            Ok(src) => match Settings::parse(&src) {
                Ok(s) => LoadOutcome::Loaded(s),
                Err(e) => LoadOutcome::Recovered(Settings::default(), e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                LoadOutcome::Missing(Settings::default())
            }
            Err(e) => LoadOutcome::Recovered(Settings::default(), e.to_string()),
        }
    }

    /// Writes to a temporary file next to `path`, then renames it over, so a crash
    /// mid-write cannot leave a half-written settings file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(
            path,
            &toml::to_string_pretty(self).expect("settings serialize"),
        )
    }
}

/// Atomically writes `content` to `path` using a PID- and sequence-unique temp file.
pub(crate) fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    let tmp = path.with_file_name(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(e) = std::fs::write(&tmp, content) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("trailmix-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("settings.toml")
    }

    #[test]
    fn keybindings_round_trip_and_old_files_still_load() {
        let mut s = Settings::default();
        s.keybindings
            .insert("file.copy".into(), vec!["Mod+Shift+C".into()]);
        s.keybindings.insert("file.cut".into(), vec![]);
        let p = tmp("keys");
        s.save(&p).unwrap();
        assert!(matches!(Settings::load(&p), LoadOutcome::Loaded(l) if l == s));
        let old = Settings::parse("version = 1\ntheme = \"trailmix-light\"\n").unwrap();
        assert!(old.keybindings.is_empty());
    }

    #[test]
    fn missing_file_gives_defaults() {
        assert!(
            matches!(Settings::load(&tmp("missing")), LoadOutcome::Missing(s) if s == Settings::default())
        );
    }

    #[test]
    fn save_then_load_round_trips() {
        let p = tmp("roundtrip");
        let s = Settings {
            theme: "trailmix-light".into(),
            show_hidden_files: true,
            ..Settings::default()
        };
        s.save(&p).unwrap();
        assert!(matches!(Settings::load(&p), LoadOutcome::Loaded(l) if l == s));
        assert!(!p.with_extension("toml.tmp").exists());
    }

    #[test]
    fn corrupt_file_recovers_to_defaults() {
        let p = tmp("corrupt");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "theme = [[[").unwrap();
        assert!(
            matches!(Settings::load(&p), LoadOutcome::Recovered(s, _) if s == Settings::default())
        );
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated_and_old_versions_migrate() {
        let s = Settings::parse("version = 0\ntheme = \"x\"\nfuture_key = 1\n").unwrap();
        assert_eq!(s.version, CURRENT_VERSION);
        assert_eq!(s.theme, "x");
        assert!(!s.show_hidden_files);
        assert!(!s.keep_in_background);
        assert!(!s.auto_start);
        assert!(s.start_in_background);
        assert!(s.restore_session);
        assert_eq!(s.global_hotkey, "Ctrl+Alt+E");
        assert_eq!(s.tab_bar_position, "top");
        assert_eq!(s.tab_bar_visibility, "always");
        assert_eq!(s.tab_bar_size, "normal");
        assert_eq!(s.recents_limit, 8);
        assert!(s.notify_file_changes);
        assert!(s.watch_folders.is_empty());
    }
}
