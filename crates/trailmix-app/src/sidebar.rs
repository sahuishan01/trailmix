//! The sidebar: standard places, drives and folders the user pinned.

use crate::app::{App, home_dir};
use crate::view::c;
use rune::{Cursor, El, ScrollSpec, col, el, row, text};
use std::path::{Path, PathBuf};
use trailmix_core::places::{Place, drives, standard_places};
use trailmix_explorer::Command;

pub const WIDTH: f32 = 176.0;
const MAX_PINS: usize = 50;

impl App {
    pub fn sidebar_extent(&self) -> f32 {
        if self.settings.show_sidebar {
            WIDTH + 1.0
        } else {
            0.0
        }
    }

    pub fn set_sidebar(&mut self, on: bool) {
        self.settings.show_sidebar = on;
        self.save_settings();
    }

    /// Pins the one selected folder, or the open folder when nothing is selected.
    pub fn pin_selected(&mut self) {
        let sel = self.explorer.active().selected_paths();
        let target = match sel.as_slice() {
            [one] if one.is_dir() => one.clone(),
            [] => self.explorer.active().path().to_path_buf(),
            _ => return,
        };
        self.pin(target);
    }

    pub fn pin(&mut self, path: PathBuf) {
        if self.settings.favorites.contains(&path) || self.settings.favorites.len() >= MAX_PINS {
            return;
        }
        self.settings.favorites.push(path);
        self.save_settings();
    }

    pub fn unpin(&mut self, path: &Path) {
        self.settings.favorites.retain(|p| p != path);
        self.save_settings();
    }

    /// Fixed places and drives, listed once and refreshed when the app is asked to.
    pub fn refresh_places(&mut self) {
        let mut v = standard_places(&home_dir());
        v.extend(drives());
        self.places = v;
    }
}

fn entry(s: &App, key: String, label: &str, path: PathBuf, pinned: bool) -> El {
    let k = &s.theme.tokens;
    let here = s.explorer.active().path() == path;
    let go = path.clone();
    let mut r = row()
        .key(key.clone())
        .role("link")
        .label(label.to_string())
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .items_center()
        .fill(if here {
            c(&k.accent).alpha(0.16)
        } else {
            rune::color::Color::TRANSPARENT
        })
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App| s.dispatch(Command::Navigate(go.clone())))
        .child(
            text(label.to_string())
                .color(if here { c(&k.text) } else { c(&k.text_muted) })
                .truncate()
                .grow(1.0),
        );
    if pinned {
        let gone = path;
        r = r.child(
            el().key(format!("{key}-unpin"))
                .role("button")
                .label("Unpin")
                .size(18.0, 18.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.unpin(&gone))
                .child(text("×").color(c(&k.text_muted))),
        );
    }
    r
}

pub fn sidebar(s: &App) -> El {
    if !s.settings.show_sidebar {
        return el().key("sidebar-none");
    }
    let k = &s.theme.tokens;
    let head = |t: &str| text(t.to_string()).color(c(&k.text_muted)).px(8.0);
    let mut body = col().w_full().gap(2.0).px(6.0).py(8.0);
    if !s.settings.favorites.is_empty() {
        body = body.child(head("Pinned"));
        for (i, p) in s.settings.favorites.iter().enumerate() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string());
            body = body.child(entry(s, format!("pin-{i}"), &name, p.clone(), true));
        }
    }
    body = body.child(head("Places"));
    let (places, drive): (Vec<&Place>, Vec<&Place>) = s
        .places
        .iter()
        .partition(|p| p.path.starts_with(home_dir()));
    for (i, p) in places.iter().enumerate() {
        body = body.child(entry(
            s,
            format!("place-{i}"),
            &p.name,
            p.path.clone(),
            false,
        ));
    }
    if !drive.is_empty() {
        body = body.child(head("Drives"));
        for (i, p) in drive.iter().enumerate() {
            body = body.child(entry(
                s,
                format!("drive-{i}"),
                &p.name,
                p.path.clone(),
                false,
            ));
        }
    }
    row()
        .key("sidebar")
        .h_full()
        .min_h(0.0)
        .child(
            col()
                .role("navigation")
                .label("Places")
                .w(WIDTH)
                .h_full()
                .min_h(0.0)
                .fill(c(&k.surface))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .child(el().w(1.0).h_full().fill(c(&k.border)))
}
