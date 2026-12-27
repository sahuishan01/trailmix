//! Running commands by id, the command palette and the settings screen's state.
//! Shortcuts, the palette, the right-click menu and (later) plugins all end up here.

use crate::app::App;
use rune::{Key, KeyEvent, TextEdit};
use trailmix_commands::{BUILTIN, Chord, ExtraCommand, Keymap, fuzzy};
use trailmix_core::SortKey;
use trailmix_core::group::GroupBy;
use trailmix_explorer::menu::MenuAction;
use trailmix_explorer::{Command, Select};
use trailmix_theme::Theme;

/// One line in the palette.
#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub id: String,
    pub title: String,
    pub keys: String,
    /// Character positions in `title` that matched the query.
    pub at: Vec<usize>,
}

pub struct Palette {
    pub query: TextEdit,
    pub items: Vec<PaletteItem>,
    pub sel: usize,
    /// The query `items` was computed for.
    pub shown_query: String,
}

pub const GLOBAL_HOTKEY_ID: &str = "app.global_hotkey";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsSection {
    #[default]
    All,
    Appearance,
    Files,
    TabBar,
    Recents,
    Watcher,
    Startup,
    Web,
    Performance,
    Plugins,
    Shortcuts,
    Updates,
}

pub struct SettingsUi {
    /// What the search box at the top of Settings holds.
    pub query: TextEdit,
    /// The command whose shortcut is being recorded: the next chord pressed is its new one.
    pub recording: Option<String>,
    /// GitHub repo or `.tmplugin` release URL for installing a plugin in Settings.
    pub plugin_url: TextEdit,
    /// Active section filter in the Settings sidebar (`All` shows every section).
    pub section: SettingsSection,
}

#[derive(Default)]
pub struct Overlays {
    pub palette: Option<Palette>,
    pub settings: Option<SettingsUi>,
    pub bulk: Option<crate::bulk::BulkUi>,
    pub theme_editor: Option<crate::themeedit::ThemeEditor>,
}

pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

/// The chord a key event stands for, if it can be a shortcut at all.
pub fn chord_of(ev: &KeyEvent) -> Option<Chord> {
    let m = ev.mods;
    let primary = m.ctrl || m.cmd;
    let name = |n: &str| Some(Chord::new(primary, m.shift, m.alt, n));
    match &ev.key {
        Key::Command(c) => Some(Chord::new(true, m.shift, m.alt, &c.to_string())),
        Key::Text(t) if t == " " && (primary || m.alt) => name("space"),
        // Plain typing is never a shortcut; Alt+letter can be.
        Key::Text(t) if m.alt && t.chars().count() == 1 => {
            Some(Chord::new(primary, m.shift, true, t))
        }
        Key::Enter => name("enter"),
        Key::Backspace => name("backspace"),
        Key::Delete => name("delete"),
        Key::Left => name("left"),
        Key::Right => name("right"),
        Key::Up => name("up"),
        Key::Down => name("down"),
        Key::Home => name("home"),
        Key::End => name("end"),
        Key::PageUp => name("pageup"),
        Key::PageDown => name("pagedown"),
        Key::Insert => name("insert"),
        Key::Tab => name("tab"),
        Key::Escape => name("escape"),
        Key::ContextMenu => name("contextmenu"),
        Key::Function(n) => name(&format!("f{n}")),
        _ => None,
    }
}

impl App {
    pub fn rebuild_keymap(&mut self) {
        self.keymap = Keymap::build(&self.settings.keybindings, &self.extra_commands);
    }

    pub fn set_extra_commands(&mut self, extra: Vec<ExtraCommand>) {
        self.extra_commands = extra;
        self.rebuild_keymap();
    }

    pub fn save_settings(&mut self) {
        if let Err(e) = self.settings.save(&self.config_path) {
            // Failing to persist must never break the UI, but the user should know.
            self.notice = Some(format!("Could not save settings: {e}"));
        }
    }

    /// Runs a command by id. Returns false when the id is unknown.
    pub fn run_command(&mut self, id: &str) -> bool {
        use Command as C;
        match id {
            "nav.back" => self.dispatch(C::Back),
            "nav.forward" => self.dispatch(C::Forward),
            "nav.up" => self.dispatch(C::Up),
            "nav.refresh" => {
                self.sizes.clear();
                self.dispatch(C::Refresh)
            }
            "nav.address" => self.begin_address_edit(),
            "theme.edit" => self.open_theme_editor(),
            "nav.connect" => {
                self.begin_address_edit();
                self.address = TextEdit::new("smb://");
            }
            "tab.new" => self.dispatch(C::NewTab),
            "tab.close" => self.dispatch(C::CloseTab),
            "tab.next" => self.dispatch(C::NextTab),
            "tab.prev" => self.dispatch(C::PrevTab),
            "file.open" => self.dispatch(C::OpenFocused),
            "file.open_new_tab" => self.menu_pick(MenuAction::OpenInNewTab),
            "file.copy" => self.dispatch(C::Copy),
            "file.cut" => self.dispatch(C::Cut),
            "file.paste" => self.dispatch(C::Paste),
            "file.copy_path" => self.menu_pick(MenuAction::CopyPath),
            "file.rename" => self.rename_selection(),
            "file.bulk_rename" => self.open_bulk_rename(),
            "file.trash" => self.dispatch(C::Trash),
            "file.new_folder" => self.dispatch(C::NewFolder),
            "file.new_file" => self.dispatch(C::NewFile),
            "file.compress" => self.menu_pick(MenuAction::Compress),
            "file.extract" => self.menu_pick(MenuAction::Extract),
            "file.properties" => self.menu_pick(MenuAction::Properties),
            "file.checksum" => self.show_checksum(),
            "view.quick_look" => self.toggle_quick_look(),
            "plugin.install" => self.begin_plugin_install(),
            "edit.undo" => self.dispatch(C::Undo),
            "edit.redo" => self.dispatch(C::Redo),
            "edit.select_all" => self.dispatch(C::Select(Select::All)),
            "view.hidden" => {
                self.dispatch(C::ToggleHidden);
                self.settings.show_hidden_files = self.explorer.active().show_hidden;
                self.save_settings();
            }
            "view.preview" => self.set_preview(!self.settings.show_preview),
            "view.sidebar" => self.set_sidebar(!self.settings.show_sidebar),
            "view.tab_bar" => {
                self.settings.tab_bar_visibility = if self.settings.tab_bar_visibility == "hidden" {
                    "always".into()
                } else {
                    "hidden".into()
                };
                self.save_settings();
            }
            "recents.clear" => self.clear_recents(),
            "view.glass" => self.set_glass(!self.settings.glass),
            "view.perf_overlay" => self.set_perf_overlay(!self.settings.perf_overlay),
            "view.sort_name" => self.dispatch(C::SortBy(SortKey::Name)),
            "view.sort_size" => self.dispatch(C::SortBy(SortKey::Size)),
            "view.sort_modified" => self.dispatch(C::SortBy(SortKey::Modified)),
            "view.split" => self.dispatch(C::ToggleSplit),
            "pane.swap" => self.dispatch(C::SwapPane),
            "pane.copy_other" => self.dispatch(C::CopyToOther),
            "pane.move_other" => self.dispatch(C::MoveToOther),
            "view.group_next" => {
                let next = self.explorer.active().group.next();
                self.dispatch(C::SetGroup(next));
            }
            "app.check_updates" => self.check_for_updates(true),
            "app.install_update" => self.install_update(),
            "app.whats_new" => self.open_whats_new(),
            "tab.reopen" => self.reopen_closed_tab(),
            "tab.pin" => self.toggle_pin_active_tab(),
            "tools.duplicates" => self.open_dupes(),
            "view.grid" => self.toggle_grid(),
            "view.reset_folder" => self.reset_folder_view(),
            "view.group_none" => self.dispatch(C::SetGroup(GroupBy::None)),
            "view.group_kind" => self.dispatch(C::SetGroup(GroupBy::Kind)),
            "view.group_modified" => self.dispatch(C::SetGroup(GroupBy::Modified)),
            "view.group_size" => self.dispatch(C::SetGroup(GroupBy::Size)),
            "view.group_name" => self.dispatch(C::SetGroup(GroupBy::Name)),
            "view.theme" => self.toggle_theme(),
            "menu.context" => self.open_menu_at_selection(),
            "search.focus" => self.begin_search(),
            "palette.open" => self.open_palette(),
            "settings.open" => self.open_settings(),
            "app.quit" => self.want_quit = true,
            other if other.starts_with("workspace.") => return self.run_workspace_command(other),
            other if other.starts_with("tag.") => return self.run_tag_command(other),
            other if other.starts_with("filter.") => return self.run_filter_command(other),
            other => return self.run_extra_command(other),
        }
        true
    }

    /// Hook for commands that plugins add.
    fn run_extra_command(&mut self, id: &str) -> bool {
        self.run_plugin_command(id)
    }

    // ---- palette

    pub fn open_palette(&mut self) {
        self.close_menu();
        self.overlays.settings = None;
        self.overlays.palette = Some(Palette {
            query: TextEdit::new(""),
            items: Vec::new(),
            sel: 0,
            shown_query: String::new(),
        });
        self.palette_refresh();
    }

    pub fn close_palette(&mut self) {
        self.overlays.palette = None;
    }

    pub fn shortcut_text(&self, id: &str) -> String {
        self.keymap
            .chords_for(id)
            .first()
            .map(|c| c.display(is_mac()))
            .unwrap_or_default()
    }

    /// Recomputes the matches for what has been typed.
    pub fn palette_refresh(&mut self) {
        let Some(p) = self.overlays.palette.as_ref() else {
            return;
        };
        let q = p.query.text.clone();
        let _ = &p;
        let mut all: Vec<(&str, String)> = BUILTIN
            .iter()
            .map(|c| (c.id, c.title.to_string()))
            .collect();
        let extra: Vec<(String, String)> = self
            .extra_commands
            .iter()
            .map(|e| (e.id.clone(), e.title.clone()))
            .collect();
        all.extend(extra.iter().map(|(i, t)| (i.as_str(), t.clone())));
        let ws: Vec<(String, String)> = self
            .workspaces
            .items
            .iter()
            .enumerate()
            .flat_map(|(i, w)| {
                [
                    (
                        format!("workspace.open.{i}"),
                        format!("Workspace: {}", w.name),
                    ),
                    (
                        format!("workspace.delete.{i}"),
                        format!("Delete workspace: {}", w.name),
                    ),
                ]
            })
            .collect();
        all.extend(ws.iter().map(|(i, t)| (i.as_str(), t.clone())));
        let mut scored: Vec<(i32, usize, PaletteItem)> = all
            .into_iter()
            .enumerate()
            .filter_map(|(order, (id, title))| {
                let m = fuzzy(&q, &title)?;
                Some((
                    m.score,
                    order,
                    PaletteItem {
                        id: id.to_string(),
                        keys: self.shortcut_text(id),
                        title,
                        at: m.at,
                    },
                ))
            })
            .collect();
        // Best match first; ties keep the registry's order.
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let items: Vec<PaletteItem> = scored.into_iter().map(|(_, _, i)| i).collect();
        if let Some(p) = self.overlays.palette.as_mut() {
            p.sel = p.sel.min(items.len().saturating_sub(1));
            p.items = items;
            p.shown_query = q;
        }
    }

    /// Called every frame: keeps results in step with what has been typed.
    pub fn sync_overlays(&mut self) -> bool {
        let mut changed = false;
        let stale = self
            .overlays
            .palette
            .as_ref()
            .is_some_and(|p| p.query.text != p.shown_query);
        if stale {
            if let Some(p) = self.overlays.palette.as_mut() {
                p.shown_query = p.query.text.clone();
                p.sel = 0;
            }
            self.palette_refresh();
            changed = true;
        }
        self.sync_bulk() | self.sync_search() | changed
    }

    pub fn palette_move(&mut self, delta: i32) {
        if let Some(p) = self.overlays.palette.as_mut() {
            let n = p.items.len() as i32;
            if n > 0 {
                p.sel = (p.sel as i32 + delta).rem_euclid(n) as usize;
            }
        }
    }

    /// Runs the highlighted command and closes the palette.
    pub fn palette_run(&mut self) {
        let id = self
            .overlays
            .palette
            .as_ref()
            .and_then(|p| p.items.get(p.sel))
            .map(|i| i.id.clone());
        self.close_palette();
        if let Some(id) = id {
            self.run_command(&id);
        }
    }

    pub fn palette_run_at(&mut self, i: usize) {
        if let Some(p) = self.overlays.palette.as_mut() {
            p.sel = i;
        }
        self.palette_run();
    }

    // ---- settings

    pub fn open_settings(&mut self) {
        self.close_menu();
        self.overlays.palette = None;
        self.overlays.settings = Some(SettingsUi {
            query: TextEdit::new(""),
            recording: None,
            plugin_url: TextEdit::new(""),
            section: SettingsSection::All,
        });
    }

    pub fn close_settings(&mut self) {
        self.overlays.settings = None;
    }

    pub fn set_theme_by_id(&mut self, id: &str) {
        let found = Theme::find_builtin(id)
            .or_else(|| self.custom_themes.iter().find(|t| t.id == id).cloned());
        if let Some(t) = found {
            self.settings.theme = t.id.clone();
            self.theme = t;
            self.apply_icon();
            self.refresh_material();
            self.push_theme_to_plugins();
            self.save_settings();
        }
    }

    pub fn set_window_material(&mut self, name: &str) {
        self.settings.window_material = name.to_string();
        self.refresh_material();
        self.save_settings();
    }

    pub fn step_surface_opacity(&mut self, delta: i32) {
        let v = (i32::from(self.settings.surface_opacity) + delta).clamp(20, 100);
        self.settings.surface_opacity = v as u8;
        self.save_settings();
    }

    pub fn step_tint_strength(&mut self, delta: i32) {
        let v = (i32::from(self.settings.tint_strength) + delta).clamp(0, 150);
        self.settings.tint_strength = v as u8;
        self.refresh_material();
        self.save_settings();
    }

    /// What the Window setting means on this machine.
    pub fn material_plan(&self) -> trailmix_material::Resolved {
        // Only the Window setting picks a system material: "None" is none whatever Glass says
        // (Glass then frosts a backdrop inside the window instead).
        let kind = trailmix_material::Kind::parse(&self.settings.window_material);
        trailmix_material::resolve(self.os, kind)
    }

    /// Applies the Window setting live: a native backdrop through Rune (queued for the next
    /// poll), or Windows' blur/acrylic behind the window, tinted by the theme.
    pub fn refresh_material(&mut self) {
        use trailmix_material::{Accent, Resolved, abgr};
        let k = &self.theme.tokens;
        let (native, accent) = match self.material_plan() {
            Resolved::Plain => (rune::WindowBackdrop::None, None),
            Resolved::Native(kind) => (crate::glass::material_of(kind), None),
            Resolved::Accent(a) => {
                let scale = f32::from(self.settings.tint_strength) / 100.0;
                let by = |a: u8| (f32::from(a) * scale).round().clamp(0.0, 255.0) as u8;
                let tint = match a {
                    Accent::Acrylic => {
                        // The theme's own tint alpha, scaled.
                        let own = trailmix_material::abgr(&k.glass_tint.0, None) >> 24;
                        abgr(&k.glass_tint.0, Some(by(own as u8)))
                    }
                    Accent::Blur => abgr(&k.bg_window.0, Some(by(0x66))),
                    // Mica is muted and nearly flat: a calm, fairly opaque wash.
                    Accent::MicaWash => abgr(&k.bg_window.0, Some(by(0xb8))),
                };
                (rune::WindowBackdrop::None, Some((a, tint)))
            }
        };
        self.accent_on = trailmix_material::set_accent(accent);
        self.pending_backdrop = Some(native);
    }

    pub fn set_glass(&mut self, on: bool) {
        self.settings.glass = on;
        self.save_settings();
        self.refresh_material();
    }

    pub fn set_color_rows(&mut self, on: bool) {
        self.settings.color_code_rows = on;
        self.save_settings();
    }

    pub fn set_animation_speed(&mut self, v: f32) {
        self.settings.animation_speed = v.clamp(0.0, 10.0);
        self.save_settings();
    }

    pub fn set_default_hidden(&mut self, on: bool) {
        self.settings.show_hidden_files = on;
        if self.explorer.active().show_hidden != on {
            self.dispatch(Command::ToggleHidden);
        }
        self.save_settings();
    }

    pub fn start_recording(&mut self, id: &str) {
        if let Some(s) = self.overlays.settings.as_mut() {
            s.recording = Some(id.to_string());
        }
        // Move focus off the search box so the next key is heard as the shortcut.
        self.want_focus = Some((format!("rec-{id}"), 0));
    }

    /// Feeds a key to the shortcut recorder. Returns true if it consumed the key.
    pub fn record_key(&mut self, ev: &KeyEvent) -> bool {
        let Some(id) = self
            .overlays
            .settings
            .as_ref()
            .and_then(|s| s.recording.clone())
        else {
            return false;
        };
        match chord_of(ev) {
            Some(ch) if ch.key == "escape" && !ch.primary && !ch.alt && !ch.shift => {
                self.stop_recording();
            }
            Some(ch) if !ch.primary && !ch.alt && !is_function_like(&ch.key) => {
                // A bare letter or arrow would fire while browsing the list, so ask for a modifier.
                self.notice =
                    Some("Use a modifier (Ctrl, Alt) or a function key for shortcuts".into());
            }
            Some(ch) if id == GLOBAL_HOTKEY_ID => {
                if !(ch.primary || ch.alt || ch.shift) {
                    self.notice = Some(
                        "Global hotkey needs at least one modifier (Ctrl, Alt, or Shift)".into(),
                    );
                    self.stop_recording();
                    return true;
                }
                self.settings.global_hotkey = ch.to_config();
                self.notice = None;
                self.sync_global_hotkey();
                self.save_settings();
                if self.hotkey_error.is_none() {
                    self.info = Some(format!(
                        "Global open hotkey set to {}",
                        ch.display(is_mac())
                    ));
                }
                self.stop_recording();
            }
            Some(ch) => {
                let taken = trailmix_commands::rebind(
                    &mut self.settings.keybindings,
                    &self.extra_commands,
                    &id,
                    &ch,
                );
                self.rebuild_keymap();
                self.save_settings();
                self.info = Some(match taken {
                    Some(o) => format!(
                        "{} now runs this; it no longer runs {o}",
                        ch.display(is_mac())
                    ),
                    None => format!("Shortcut set to {}", ch.display(is_mac())),
                });
                self.stop_recording();
            }
            None => {}
        }
        true
    }

    fn stop_recording(&mut self) {
        if let Some(s) = self.overlays.settings.as_mut() {
            s.recording = None;
        }
    }

    pub fn reset_shortcut(&mut self, id: &str) {
        if id == GLOBAL_HOTKEY_ID {
            self.settings.global_hotkey = "Ctrl+Alt+E".into();
            self.notice = None;
            self.sync_global_hotkey();
            self.save_settings();
            return;
        }
        trailmix_commands::reset(&mut self.settings.keybindings, id);
        self.rebuild_keymap();
        self.save_settings();
    }

    pub fn clear_shortcut(&mut self, id: &str) {
        if id == GLOBAL_HOTKEY_ID {
            self.settings.global_hotkey.clear();
            self.notice = None;
            self.sync_global_hotkey();
            self.save_settings();
            return;
        }
        trailmix_commands::unbind(&mut self.settings.keybindings, id);
        self.rebuild_keymap();
        self.save_settings();
    }
}

fn is_function_like(key: &str) -> bool {
    key.starts_with('f') && key.len() > 1 || matches!(key, "contextmenu" | "delete" | "insert")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_of_ignores_plain_typing_and_captures_shortcuts() {
        let plain = KeyEvent {
            key: Key::Text("a".into()),
            mods: Default::default(),
        };
        assert_eq!(chord_of(&plain), None);
        let alt_x = KeyEvent {
            key: Key::Text("x".into()),
            mods: rune::Mods {
                alt: true,
                ..Default::default()
            },
        };
        assert_eq!(chord_of(&alt_x), Some(Chord::new(false, false, true, "x")));
        let alt_shift_x = KeyEvent {
            key: Key::Text("x".into()),
            mods: rune::Mods {
                alt: true,
                shift: true,
                ..Default::default()
            },
        };
        assert_eq!(
            chord_of(&alt_shift_x),
            Some(Chord::new(false, true, true, "x"))
        );
    }
}
