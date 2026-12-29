//! Connects the plugin host to the app: starts it, runs plugin commands, applies what plugins
//! ask for, and keeps them told about the theme.

use crate::app::{App, Msg};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use trailmix_explorer::Command;
use trailmix_plugin::{Action, Context, Event, Host};

const MAX_NOTICE_CHARS: usize = 200;
/// State for a plugin-rendered declarative UI modal (`Action::OpenUi`).
#[derive(Default)]
pub struct PluginUiState {
    pub open: bool,
    pub plugin_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub body: Vec<trailmix_plugin::UiNode>,
}

const MAX_COPY_BYTES: usize = 64 * 1024;

/// Plugin text goes in the status bar: one line, bounded, no control characters.
fn tidy(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NOTICE_CHARS)
        .collect()
}

impl App {
    pub fn plugins_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .map(|p| p.join("plugins"))
            .unwrap_or_else(|| PathBuf::from("plugins"))
    }

    /// Reads the manifests under `dir` (nothing else) and registers their commands.
    pub fn start_plugins(&mut self, dir: &Path) {
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let sink = Arc::new(move |e: Event| {
            let _ = tx.send(Msg::Plugin(e));
            if let Some(w) = &waker {
                w();
            }
        });
        let (host, problems) = Host::scan(dir, &self.settings.disabled_plugins, sink);
        self.plugin_problems = problems
            .iter()
            .map(|p| format!("{}: {}", p.dir.display(), p.error))
            .collect();
        self.plugins = Some(Arc::new(host));
        self.push_theme_to_plugins();
        self.refresh_plugin_commands();
    }

    pub fn refresh_plugin_commands(&mut self) {
        let cmds = self
            .plugins
            .as_ref()
            .map(|h| h.commands())
            .unwrap_or_default();
        self.set_extra_commands(cmds);
    }

    pub fn push_theme_to_plugins(&self) {
        if let (Some(h), Ok(json)) = (
            &self.plugins,
            serde_json::to_string(&serde_json::json!({
                "id": self.theme.id,
                "name": self.theme.name,
                "dark": self.theme.dark,
                "tokens": self.theme.tokens.plugin_view(),
            })),
        ) {
            h.push_theme(&json);
        }
    }

    /// Runs a plugin's command. False if no plugin provides it.
    pub(crate) fn run_plugin_command(&mut self, id: &str) -> bool {
        let Some(host) = self.plugins.clone().filter(|h| h.owns(id)) else {
            return false;
        };
        let t = self.explorer.active();
        let (via, chord) = self.plugin_trigger.clone();
        if let Some(when) = self
            .extra_commands
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.when.clone())
        {
            let sel = t.selected_paths();
            let ok = !sel.is_empty()
                && match when.as_str() {
                    "file" => sel.iter().all(|p| !p.is_dir()),
                    "folder" => sel.iter().all(|p| p.is_dir()),
                    _ => true,
                };
            if !ok {
                // A shortcut that cannot apply is left for the app; anything else says why.
                if via != trailmix_plugin::Via::Shortcut {
                    self.notice = Some(match when.as_str() {
                        "file" => "Select a file first".into(),
                        "folder" => "Select a folder first".into(),
                        _ => "Select something first".into(),
                    });
                    return true;
                }
                return false;
            }
        }
        let sel = t.selected_paths();
        if id == "disk-analyzer.analyze_selection"
            && let [one] = sel.as_slice()
            && one.is_dir()
        {
            let dir = one.clone();
            self.open_disk_analyzer(dir);
            return true;
        }
        let ctx = Context {
            via,
            chord,
            cwd: t.path().display().to_string(),
            selection: sel.iter().map(|p| p.display().to_string()).collect(),
        };
        if let Err(e) = host.run_command(id, &ctx) {
            self.notice = Some(tidy(&e));
        }
        true
    }

    pub(crate) fn plugin_event(&mut self, e: Event) {
        match e {
            Event::Actions {
                plugin,
                actions,
                denied,
                ..
            } => {
                let mut navigated = false;
                let mut opened_webview = false;
                let mut opened_analyzer = false;
                let mut opened_ui = false;
                for a in actions {
                    match &a {
                        Action::Navigate { .. } => {
                            if navigated {
                                continue;
                            }
                            navigated = true;
                        }
                        Action::OpenWebView { .. } => {
                            if opened_webview {
                                continue;
                            }
                            opened_webview = true;
                        }
                        Action::OpenDiskAnalyzer { .. } => {
                            if opened_analyzer {
                                continue;
                            }
                            opened_analyzer = true;
                        }
                        Action::OpenUi { .. } => {
                            if opened_ui {
                                continue;
                            }
                            opened_ui = true;
                        }
                        _ => {}
                    }
                    self.apply_action(&plugin, a);
                }
                if !denied.is_empty() {
                    self.notice = Some(tidy(&format!(
                        "{plugin} asked for {} without permission",
                        denied.join(", ")
                    )));
                }
            }
            Event::Columns {
                column,
                paths,
                values,
                ..
            } => self.store_cells(column, paths, values),
            Event::ColumnsDropped { column, paths, .. } => {
                for p in paths {
                    self.column_asked
                        .remove(&(column.clone(), PathBuf::from(p)));
                }
            }
            Event::Failed { plugin, error } => {
                self.notice = Some(tidy(&format!("{plugin} failed: {error}")))
            }
            Event::Tripped { plugin, reason } => {
                self.notice = Some(tidy(&format!(
                    "{plugin} is switched off for this session: {reason}"
                )));
                self.refresh_plugin_commands();
            }
        }
    }

    fn apply_action(&mut self, plugin_id: &str, a: Action) {
        match a {
            Action::Notify { text } => self.info = Some(tidy(&text)),
            Action::Copy { text } => {
                if text.len() <= MAX_COPY_BYTES {
                    self.clipboard_out = Some(text);
                } else {
                    self.notice = Some("A plugin tried to copy more than 64 KiB; ignored".into());
                }
            }
            Action::Navigate { path } => {
                let p = PathBuf::from(path);
                if p.is_dir() {
                    self.dispatch(Command::Navigate(p));
                } else {
                    self.notice = Some(tidy(&format!(
                        "A plugin asked to open a folder that does not exist: {}",
                        p.display()
                    )));
                }
            }
            Action::OpenWebView { url } => {
                self.open_web_tab(&url);
            }
            Action::CloseWebView => self.close_webview(),
            Action::OpenDiskAnalyzer { path } => {
                let p = PathBuf::from(path);
                if p.is_dir() {
                    self.open_disk_analyzer(p);
                } else {
                    self.notice = Some(tidy(&format!(
                        "A plugin asked to analyze a folder that does not exist: {}",
                        p.display()
                    )));
                }
            }
            Action::OpenUi {
                title,
                subtitle,
                body,
            } => {
                if let Err(e) = trailmix_plugin::UiNode::validate_tree(&body) {
                    self.notice = Some(tidy(&format!("{plugin_id} UI rejected: {e}")));
                    return;
                }
                self.plugin_ui = PluginUiState {
                    open: true,
                    plugin_id: plugin_id.to_string(),
                    title: tidy(&title),
                    subtitle: subtitle.map(|s| tidy(&s)),
                    body,
                };
                self.show_pane(crate::app::ActivePane::PluginUi);
            }
            Action::CloseUi => {
                self.close_plugin_ui();
            }
        }
    }

    pub fn close_plugin_ui(&mut self) {
        self.plugin_ui.open = false;
        if self.active_pane == crate::app::ActivePane::PluginUi {
            self.show_pane(crate::app::ActivePane::Files);
        }
    }

    pub fn invoke_plugin_ui_action(&mut self, plugin_id: String, action: String) {
        let cmd_id = if action.starts_with(&format!("{plugin_id}.")) {
            action
        } else {
            format!("{plugin_id}.{action}")
        };
        self.run_plugin_command(&cmd_id);
    }

    pub fn set_plugin_enabled(&mut self, id: &str, on: bool) {
        self.settings.disabled_plugins.retain(|d| d != id);
        if !on {
            self.settings.disabled_plugins.push(id.to_string());
        }
        if let Some(h) = &self.plugins {
            h.set_enabled(id, on);
        }
        self.refresh_plugin_commands();
        self.save_settings();
    }
}

/// Menu labels must be `'static`; each distinct title is leaked once (plugin titles are few and
/// capped by the manifest), not once per right-click.
fn static_label(title: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache
        .entry(title.to_string())
        .or_insert_with(|| Box::leak(title.to_string().into_boxed_str()))
}

impl App {
    /// Adds the enabled plugins' menu commands that fit what was right-clicked.
    pub(crate) fn add_plugin_menu_items(
        &mut self,
        items: &mut Vec<trailmix_explorer::menu::MenuItem>,
        target: trailmix_explorer::menu::Target,
    ) {
        use trailmix_explorer::menu::{MenuAction, MenuItem, Target};
        self.plugin_menu.clear();
        let on_dir = matches!(target, Target::Entry(_))
            && self
                .explorer
                .active()
                .selected_paths()
                .iter()
                .all(|p| p.is_dir());
        let wanted = |on: &str| match (target, on) {
            (Target::Background, "background") => true,
            (Target::Entry(_), "any") => true,
            (Target::Entry(_), "folder") => on_dir,
            (Target::Entry(_), "file") => !on_dir,
            _ => false,
        };
        let mut picked: Vec<(String, String)> = Vec::new();
        for c in &self.extra_commands {
            if c.menu.as_deref().is_some_and(wanted)
                && self.plugins.as_ref().is_some_and(|h| h.owns(&c.id))
                && picked.len() < 8
            {
                picked.push((c.id.clone(), c.title.clone()));
            }
        }
        if picked.is_empty() {
            return;
        }
        items.push(MenuItem::Separator);
        for (i, (id, title)) in picked.into_iter().enumerate() {
            items.push(MenuItem::Action {
                action: MenuAction::Plugin(i as u8),
                label: static_label(&title),
                shortcut: "",
                enabled: true,
                danger: false,
            });
            self.plugin_menu.push(id);
        }
    }
}

impl App {
    /// Shows the plugins folder in the system file manager, creating it first.
    pub fn open_plugins_folder(&mut self) {
        let dir = self.plugins_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = trailmix_open::open_default(&dir) {
            self.notice = Some(format!("Could not open {}: {e}", dir.display()));
        }
    }
}

const MAX_CELLS: usize = 20_000;

impl App {
    /// The columns the user turned on, from the plugins that are on.
    pub fn shown_plugin_columns(&self) -> Vec<trailmix_plugin::ColumnInfo> {
        let Some(h) = &self.plugins else {
            return Vec::new();
        };
        if self.settings.shown_columns.is_empty() {
            return Vec::new();
        }
        h.columns()
            .into_iter()
            .filter(|c| self.settings.shown_columns.contains(&c.id))
            .collect()
    }

    pub fn toggle_column(&mut self, id: &str) {
        if let Some(i) = self.settings.shown_columns.iter().position(|c| c == id) {
            self.settings.shown_columns.remove(i);
            if let Some(h) = &self.plugins {
                h.unload_column_owner(id, &self.settings.shown_columns);
            }
        } else {
            self.settings.shown_columns.push(id.to_string());
        }
        self.save_settings();
    }

    /// The text of a plugin column for `e`, if it is known and still current.
    pub fn cell(&self, column: &str, e: &trailmix_core::Entry) -> Option<&str> {
        self.column_cells
            .get(&(column.to_string(), e.path.clone()))
            .filter(|(m, _)| *m == e.modified)
            .map(|(_, v)| v.as_str())
    }

    /// Asks the plugins for the cells of the rows on screen (and a few around them) that are
    /// not known yet. Cheap when nothing is missing; never waits for a plugin.
    pub fn sync_columns(&mut self) {
        let shown = self.shown_plugin_columns();
        let Some(host) = self.plugins.clone().filter(|_| !shown.is_empty()) else {
            return;
        };
        if self.column_cells.len() > MAX_CELLS {
            self.column_cells.clear();
            self.column_asked.clear();
        }
        let active_is_right = self.explorer.partner().is_some()
            && self.explorer.partner_index() < Some(self.explorer.active_index());
        let rows = (self.win_size.get()[1] / crate::view::ROW_H) as usize + 24;
        // Collect pending batches from both the active pane and (in split view) the partner pane,
        // using each pane's own scroll offset.
        type AskEntry = ((String, PathBuf), Option<std::time::SystemTime>);
        let mut batches: Vec<(String, Vec<String>, Vec<AskEntry>)> = Vec::new();
        let panes: [Option<(bool, usize)>; 2] = [
            Some((false, usize::from(active_is_right))),
            self.explorer
                .partner()
                .map(|_| (true, usize::from(!active_is_right))),
        ];
        for (passive, side) in panes.into_iter().flatten() {
            let Some(tab) = (if passive {
                self.explorer.partner()
            } else {
                Some(self.explorer.active())
            }) else {
                continue;
            };
            let first = (self.scroll_pos[side].get()[0] / crate::view::ROW_H).max(0.0) as usize;
            let from = first.saturating_sub(12);
            let to = (first + rows).min(tab.display_len());
            let small_folder = tab.visible_len() <= trailmix_plugin::MAX_COLUMN_PATHS;
            for col in &shown {
                let mut any_needed = false;
                for i in from..to {
                    let Some(trailmix_explorer::Row::Entry(e)) = tab.display_row(i) else {
                        continue;
                    };
                    let key = (col.id.clone(), e.path.clone());
                    let fresh = self
                        .column_cells
                        .get(&key)
                        .is_some_and(|(m, _)| *m == e.modified);
                    if !fresh && self.column_asked.get(&key) != Some(&e.modified) {
                        any_needed = true;
                        break;
                    }
                }
                if !any_needed {
                    continue;
                }
                let mut paths: Vec<String> = Vec::new();
                let mut ask: Vec<((String, PathBuf), Option<std::time::SystemTime>)> = Vec::new();
                if small_folder {
                    // Send all folder entries together so relative columns (like Space Share)
                    // compute shares against the full folder total rather than a 1-file subset.
                    for e in tab.visible().take(trailmix_plugin::MAX_COLUMN_PATHS) {
                        let key = (col.id.clone(), e.path.clone());
                        paths.push(e.path.display().to_string());
                        ask.push((key, e.modified));
                    }
                } else {
                    for i in from..to {
                        let Some(trailmix_explorer::Row::Entry(e)) = tab.display_row(i) else {
                            continue;
                        };
                        let key = (col.id.clone(), e.path.clone());
                        let fresh = self
                            .column_cells
                            .get(&key)
                            .is_some_and(|(m, _)| *m == e.modified);
                        if fresh || self.column_asked.get(&key) == Some(&e.modified) {
                            continue;
                        }
                        paths.push(e.path.display().to_string());
                        ask.push((key, e.modified));
                        if paths.len() >= trailmix_plugin::MAX_COLUMN_PATHS {
                            break;
                        }
                    }
                }
                if !paths.is_empty() {
                    batches.push((col.id.clone(), paths, ask));
                }
            }
        }
        for (col_id, paths, ask) in batches {
            if host.request_columns(&col_id, paths).is_ok() {
                self.column_asked.extend(ask);
            }
        }
    }

    fn store_cells(&mut self, column: String, paths: Vec<String>, values: Vec<String>) {
        for (p, v) in paths.into_iter().zip(values) {
            let key = (column.clone(), PathBuf::from(p));
            let modified = self.column_asked.get(&key).copied().flatten();
            self.column_cells.insert(key, (modified, v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_strips_control_chars_and_bounds_length() {
        assert_eq!(tidy("hi\nthere\x07!"), "hithere!");
        assert_eq!(
            tidy(&"x".repeat(MAX_NOTICE_CHARS + 50)).len(),
            MAX_NOTICE_CHARS
        );
    }

    #[test]
    fn invoke_plugin_ui_action_namespaces_command_id() {
        let cmd_for = |plugin_id: &str, action: &str| {
            if action.starts_with(&format!("{plugin_id}.")) {
                action.to_string()
            } else {
                format!("{plugin_id}.{action}")
            }
        };
        assert_eq!(cmd_for("demo", "run"), "demo.run");
        assert_eq!(cmd_for("demo", "demo.run"), "demo.run");
    }
}
