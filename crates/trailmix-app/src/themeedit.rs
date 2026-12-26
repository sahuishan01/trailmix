//! The theme editor: change any colour of the current theme and watch the app follow, then save
//! it as your own theme (`<config dir>/themes/<id>.toml`). A theme file dropped on the editor is
//! imported; the file itself is the export.

use crate::app::App;
use crate::overlays::{chip, scrim};
use crate::view::c;
use rune::tok::type_;
use rune::{El, ScrollSpec, Tx, col, el, row, spacer, text, text_input};
use std::path::{Path, PathBuf};
use trailmix_theme::{Hex, Theme};

const W: f32 = 520.0;
const MAX_THEME_BYTES: u64 = 64 * 1024;
const MAX_THEMES: usize = 50;

pub struct ThemeEditor {
    /// The theme in use when the editor opened, put back on Cancel.
    original: Theme,
    /// What is being edited; the app shows it live.
    pub working: Theme,
    pub name: rune::TextEdit,
    /// One box per token, in `Tokens::all` order.
    pub fields: Vec<rune::TextEdit>,
    shown: Vec<String>,
}

fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    s.split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

impl App {
    fn themes_dir(&self) -> PathBuf {
        self.config_path.with_file_name("themes")
    }

    pub fn load_custom_themes(&mut self) {
        let mut found = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.themes_dir()) {
            for e in rd.flatten().take(MAX_THEMES * 2) {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "toml")
                    && let Some(t) = read_theme(&p)
                    && Theme::find_builtin(&t.id).is_none()
                    && !found.iter().any(|o: &Theme| o.id == t.id)
                {
                    found.push(t);
                }
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found.truncate(MAX_THEMES);
        self.custom_themes = found;
        // The theme chosen last time may be one of these.
        if self.theme.id != self.settings.theme {
            let id = self.settings.theme.clone();
            self.set_theme_by_id(&id);
        }
    }

    /// Every theme the picker offers: built in first, then yours.
    pub fn all_themes(&self) -> Vec<Theme> {
        let mut v = Theme::builtin();
        v.extend(self.custom_themes.iter().cloned());
        v
    }

    pub fn open_theme_editor(&mut self) {
        self.close_menu();
        self.overlays.palette = None;
        self.overlays.settings = None;
        let cur = self.theme.clone();
        let mut working = cur.clone();
        let own = self.custom_themes.iter().any(|t| t.id == cur.id);
        if !own {
            working.name = format!("{} (mine)", cur.name);
            working.id = slug(&working.name);
        }
        let fields: Vec<_> = working
            .tokens
            .all()
            .iter()
            .map(|(_, v)| rune::TextEdit::new(v.0.clone()))
            .collect();
        let shown = working
            .tokens
            .all()
            .iter()
            .map(|(_, v)| v.0.clone())
            .collect();
        self.overlays.theme_editor = Some(ThemeEditor {
            original: cur,
            name: rune::TextEdit::new(working.name.clone()),
            working,
            fields,
            shown,
        });
    }

    /// Applies edited colours to the app as they become valid. Called every frame.
    pub fn sync_theme_editor(&mut self) -> bool {
        let Some(ed) = self.overlays.theme_editor.as_mut() else {
            return false;
        };
        let mut changed = false;
        let names: Vec<&'static str> = ed.working.tokens.all().iter().map(|(n, _)| *n).collect();
        for (i, name) in names.into_iter().enumerate() {
            let text = ed.fields[i].text.trim().to_string();
            if text != ed.shown[i] {
                ed.shown[i] = text.clone();
                let hex = Hex(text);
                if hex.is_valid() {
                    ed.working.tokens.set(name, hex);
                    changed = true;
                }
            }
        }
        if ed.working.name != ed.name.text {
            ed.working.name = ed.name.text.clone();
        }
        if changed {
            let t = ed.working.clone();
            self.theme = t;
            self.refresh_material();
            self.apply_icon();
        }
        changed
    }

    pub fn cancel_theme_editor(&mut self) {
        if let Some(ed) = self.overlays.theme_editor.take() {
            self.theme = ed.original;
            self.refresh_material();
            self.apply_icon();
        }
    }

    /// Writes the theme to the themes folder and keeps it.
    pub fn save_theme_editor(&mut self) {
        let Some(ed) = self.overlays.theme_editor.as_ref() else {
            return;
        };
        let mut t = ed.working.clone();
        t.name = ed.name.text.trim().to_string();
        let mut id = slug(&t.name);
        if id.is_empty() {
            self.notice = Some("Give the theme a name first".into());
            return;
        }
        // The id of a built-in theme is never reused.
        if Theme::find_builtin(&id).is_some() {
            id = format!("my-{id}");
        }
        t.id = id;
        if let Err(e) = t.validate() {
            self.notice = Some(format!("The theme is not valid: {e}"));
            return;
        }
        if let Err(e) = self.store_theme(&t) {
            self.notice = Some(format!("Could not save the theme: {e}"));
            return;
        }
        self.overlays.theme_editor = None;
        self.theme = t.clone();
        self.set_theme_by_id(&t.id);
        self.info = Some(format!(
            "Saved theme “{}” in {}",
            t.name,
            self.themes_dir().display()
        ));
    }

    fn store_theme(&mut self, t: &Theme) -> std::io::Result<()> {
        if let Err(e) = t.validate() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                e.to_string(),
            ));
        }
        let dir = self.themes_dir();
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{}.toml", t.id)), t.to_toml())?;
        self.custom_themes.retain(|o| o.id != t.id);
        self.custom_themes.push(t.clone());
        self.custom_themes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(())
    }

    /// Adds a theme file someone dropped or sent; it is checked like any theme.
    pub fn import_theme_file(&mut self, path: &Path) {
        let Some(mut t) = read_theme(path) else {
            self.notice = Some(format!("{} is not a valid theme file", path.display()));
            return;
        };
        if Theme::find_builtin(&t.id).is_some() {
            t.id = format!("my-{}", t.id);
        }
        match self.store_theme(&t) {
            Ok(()) => {
                self.set_theme_by_id(&t.id);
                self.info = Some(format!("Imported theme “{}”", t.name));
            }
            Err(e) => self.notice = Some(format!("Could not import the theme: {e}")),
        }
    }

    pub fn open_themes_folder(&mut self) {
        let dir = self.themes_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = trailmix_open::open_default(&dir) {
            self.notice = Some(format!("Could not open {}: {e}", dir.display()));
        }
    }
}

/// A theme file, if it is small and valid.
fn read_theme(path: &Path) -> Option<Theme> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_THEME_BYTES {
        return None;
    }
    Theme::from_toml(&std::fs::read_to_string(path).ok()?).ok()
}

pub fn dialog(s: &App, window: (f32, f32)) -> El {
    let Some(ed) = &s.overlays.theme_editor else {
        return el();
    };
    let k = &s.theme.tokens;
    let w = (window.0 - 32.0).clamp(340.0, W);
    let h = (window.1 - 40.0).clamp(300.0, 640.0);
    let (x, y) = crate::ui::dialog_origin(
        s,
        "theme-editor",
        ((window.0 - w) / 2.0, (window.1 - h) / 2.0),
        (w, h),
        window,
    );
    let input = |key: String, label: String, edit: rune::TextEdit, i: Option<usize>| {
        el().w(110.0)
            .h(28.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .fill(c(&k.bg_recessed))
            .child({
                let e = crate::view::ink(text_input(&edit, type_::BODY), k)
                    .key(key)
                    .label(label)
                    .single_line()
                    .w_full();
                match i {
                    Some(i) => e.on_edit(move |s: &mut App| {
                        &mut s
                            .overlays
                            .theme_editor
                            .as_mut()
                            .expect("editor open")
                            .fields[i]
                    }),
                    None => e.on_edit(|s: &mut App| {
                        &mut s.overlays.theme_editor.as_mut().expect("editor open").name
                    }),
                }
            })
    };
    let mut rows = col().w_full().padding(6.0).gap(4.0);
    for (i, (name, hex)) in ed.working.tokens.all().into_iter().enumerate() {
        let valid = Hex(ed.fields[i].text.trim().to_string()).is_valid();
        rows = rows.child(
            row()
                .w_full()
                .px(8.0)
                .gap(10.0)
                .items_center()
                .child(
                    el().size(22.0, 22.0)
                        .radius(5.0)
                        .fill(c(hex))
                        .border(1.0, c(&k.border_strong)),
                )
                .child(
                    text(name.replace('_', " "))
                        .color(c(&k.text_primary))
                        .grow(1.0),
                )
                .child(input(
                    format!("theme-hex-{name}"),
                    format!("{name} colour"),
                    ed.fields[i].clone(),
                    Some(i),
                ))
                .child(
                    text(if valid { "" } else { "#rrggbb" })
                        .font(type_::LABEL)
                        .color(c(&k.danger_text))
                        .w(54.0),
                ),
        );
    }
    let panel = col()
        .key("theme-editor")
        .role("dialog")
        .label("Edit theme")
        .absolute(x, y)
        .w(w)
        .h(h)
        .radius(14.0)
        .fill(crate::glass::fill(
            s,
            &k.bg_elevated,
            crate::glass::Surface::Elevated,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .on_drop_files(|s: &mut App, files, _: &mut Tx| {
            if let Some(f) = files.first() {
                s.import_theme_file(f);
            }
        })
        .child(
            col()
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .child(crate::ui::drag_handle(
                    row()
                        .w_full()
                        .h(22.0)
                        .items_center()
                        .child(text("Edit theme").color(c(&k.text_primary))),
                    "theme-editor",
                ))
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text("Name").color(c(&k.text_secondary)).w(54.0))
                        .child(
                            input(
                                "theme-name".into(),
                                "Theme name".into(),
                                ed.name.clone(),
                                None,
                            )
                            .w(220.0),
                        ),
                )
                .child(
                    text("Colours apply as you type. Drop a theme .toml here to import it.")
                        .font(type_::LABEL)
                        .color(c(&k.text_muted)),
                ),
        )
        .child(el().w_full().h(1.0).fill(c(&k.border_subtle)))
        .child(
            col()
                .key("theme-editor-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rows),
        )
        .child(el().w_full().h(1.0).fill(c(&k.border_subtle)))
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(8.0)
                .items_center()
                .child(chip(
                    k,
                    "theme-folder".into(),
                    "Themes folder",
                    false,
                    |s| s.open_themes_folder(),
                ))
                .child(spacer())
                .child(chip(k, "theme-cancel".into(), "Cancel", false, |s| {
                    s.cancel_theme_editor()
                }))
                .child(chip(k, "theme-save".into(), "Save", true, |s| {
                    s.save_theme_editor()
                })),
        );
    let panel = crate::glass::float(s, panel, 14.0, w);
    scrim(s, "theme-editor-layer", window)
        .modal(true, |s: &mut App| s.cancel_theme_editor())
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_theme_rejects_path_traversal_id() {
        let d = std::env::temp_dir().join(format!("trailmix-demo-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut t = Theme::dark();
        t.id = "../settings".into();
        let bad = d.join("bad.toml");
        std::fs::write(&bad, t.to_toml()).unwrap();
        let mut app = App::new(d.clone(), trailmix_settings::Settings::default());
        app.config_path = d.join("cfg").join("settings.toml");
        std::fs::create_dir_all(app.config_path.parent().unwrap()).unwrap();
        app.import_theme_file(&bad);
        assert!(!app.config_path.exists());
        assert!(app.notice.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}
