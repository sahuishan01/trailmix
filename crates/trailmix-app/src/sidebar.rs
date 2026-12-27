//! The sidebar: standard places, drives and folders the user pinned.

use crate::app::{App, home_dir};
use crate::view::c;
use rune::tok::type_;
use rune::{Cursor, El, ScrollSpec, col, el, row, text};
use std::path::{Path, PathBuf};
use trailmix_core::fmt::human_size;
use trailmix_core::places::{Place, drives, standard_places};
use trailmix_explorer::Command;
use trailmix_theme::Tokens;

/// The default width; the user's is `Settings::sidebar_width`.
pub const WIDTH: f32 = 176.0;
pub const MIN_W: f32 = 140.0;
pub const MAX_W: f32 = 360.0;
/// The draggable edge between the sidebar and the list.
const HANDLE: f32 = 6.0;
const MAX_PINS: usize = 50;

impl App {
    pub fn sidebar_extent(&self) -> f32 {
        if self.settings.show_sidebar {
            self.sidebar_width() + HANDLE
        } else {
            0.0
        }
    }

    pub fn sidebar_width(&self) -> f32 {
        let w = self.settings.sidebar_width;
        if w.is_finite() {
            w.clamp(MIN_W, MAX_W)
        } else {
            WIDTH
        }
    }

    pub fn set_sidebar_width(&mut self, w: f32) {
        self.settings.sidebar_width = w.clamp(MIN_W, MAX_W);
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
        if self.drive_space_busy {
            return;
        }
        let std_places = standard_places(&home_dir());
        let std_paths: Vec<PathBuf> = std_places.iter().map(|p| p.path.clone()).collect();
        self.places = std_places;
        self.drive_space_busy = true;
        // Drive probing and free space run on a worker: a sleeping drive must not stall startup.
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-drive-space", move || {
            let drv = drives();
            let paths = std_paths
                .into_iter()
                .chain(drv.iter().map(|p| p.path.clone()));
            let found: Vec<_> = paths
                .filter_map(|p| trailmix_core::places::space_of(&p).map(|s| (p, s)))
                .collect();
            let _ = tx.send(crate::app::Msg::PlacesReady {
                drives: Some(drv),
                space: found,
            });
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.drive_space_busy = false;
        }
    }

    /// Re-reads free/total bytes for already-known places and drives without re-enumerating drives.
    pub fn refresh_drive_space_debounced(&mut self, min_age: std::time::Duration) {
        if self.drive_space_busy || self.places.is_empty() {
            return;
        }
        if !min_age.is_zero() && self.drive_space_at.is_some_and(|at| at.elapsed() < min_age) {
            return;
        }
        let paths: Vec<PathBuf> = self.places.iter().map(|p| p.path.clone()).collect();
        self.drive_space_busy = true;
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-drive-space", move || {
            let found: Vec<_> = paths
                .into_iter()
                .filter_map(|p| trailmix_core::places::space_of(&p).map(|s| (p, s)))
                .collect();
            let _ = tx.send(crate::app::Msg::PlacesReady {
                drives: None,
                space: found,
            });
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.drive_space_busy = false;
        }
    }

    /// Periodically refreshes drive free space while the window is visible and focused.
    pub fn tick_drive_space(&mut self) {
        if !self.in_background && self.focused {
            self.refresh_drive_space_debounced(std::time::Duration::from_secs(10));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    Home,
    Folder,
    Drive,
    Pin,
    Recent,
}

/// Small icons drawn from shapes, like the file icons, so they follow the theme.
fn glyph(k: &Tokens, g: Glyph, active: bool) -> El {
    let tone = if active {
        c(&k.accent)
    } else {
        c(&k.text_secondary)
    };
    match g {
        Glyph::Folder | Glyph::Pin => col()
            .size(16.0, 14.0)
            .justify_end()
            .child(el().size(7.0, 3.0).radius(1.5).fill(tone))
            .child(el().size(16.0, 10.0).radius(2.5).fill(if g == Glyph::Pin {
                tone
            } else {
                tone.alpha(0.55)
            })),
        Glyph::Recent => el()
            .size(14.0, 14.0)
            .radius(7.0)
            .border(1.4, tone)
            .center()
            .child(
                row()
                    .items_end()
                    .child(el().size(1.4, 4.0).radius(0.7).fill(tone))
                    .child(el().size(3.0, 1.4).radius(0.7).fill(tone)),
            ),
        Glyph::Home => col()
            .size(16.0, 14.0)
            .items_center()
            .justify_end()
            .child(el().size(6.0, 5.0).radius(1.0).fill(tone))
            .child(el().size(14.0, 8.0).radius(2.0).fill(tone.alpha(0.55))),
        Glyph::Drive => col().size(16.0, 14.0).justify_center().child(
            row()
                .size(16.0, 9.0)
                .radius(2.5)
                .fill(tone.alpha(0.55))
                .items_center()
                .justify_end()
                .px(2.5)
                .child(el().size(3.0, 3.0).radius(1.5).fill(tone)),
        ),
    }
}

fn entry(s: &App, key: String, label: &str, path: PathBuf, g: Glyph) -> El {
    let pinned = g == Glyph::Pin;
    let recent = g == Glyph::Recent;
    let k = &s.theme.tokens;
    let here = s.explorer.active().path() == path;
    let go = path.clone();
    let space = (g == Glyph::Drive)
        .then(|| s.drive_space.get(&path).copied())
        .flatten();
    let usage = space.map(|sp| {
        let f = sp.used_fraction();
        let tone = if f > 0.9 {
            &k.drive_critical
        } else if f > 0.75 {
            &k.drive_warn
        } else {
            &k.drive_normal
        };
        (f, c(tone), sp)
    });
    let mut r = row()
        .key(key.clone())
        .role("link")
        .label(label.to_string())
        .w_full()
        .min_h(28.0)
        .py(if usage.is_some() { 8.0 } else { 0.0 })
        .px(8.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .border(
            1.0,
            if here {
                c(&k.row_selected_border)
            } else {
                rune::color::Color::TRANSPARENT
            },
        )
        .fill(if here {
            c(&k.row_selected_bg)
        } else {
            rune::color::Color::TRANSPARENT
        })
        .hover_fill(if here {
            c(&k.row_selected_bg)
        } else {
            c(&k.row_hover)
        })
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App| s.dispatch(Command::Navigate(go.clone())))
        .child(glyph(k, g, here))
        .child({
            let name = text(label.to_string())
                .key(format!("{key}-name"))
                .color(c(&k.text_primary))
                .truncate()
                // The name gives way to the free-space figure, never the other way round.
                .shrink_by(20.0)
                .min_w(0.0);
            if let Some((f, tone, sp)) = usage {
                // Name on its own line so nothing can paint over it, then the free space,
                // then the bar.
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(name.w_full())
                    .child(
                        text(format!("{} free", human_size(sp.free)))
                            .key(format!("{key}-free"))
                            .truncate()
                            .font(type_::LABEL)
                            .color(c(&k.text_secondary)),
                    )
                    .child(
                        row()
                            .key(format!("{key}-bar"))
                            .w_full()
                            .h(4.0)
                            .radius(2.0)
                            .fill(c(&k.bg_recessed))
                            .child(el().grow(f.max(0.02)).h_full().radius(2.0).fill(tone))
                            .child(el().grow((1.0 - f).max(0.0001)).h_full()),
                    )
            } else {
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .items_center()
                    .child(name.grow(1.0))
            }
        });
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
                .child(text("×").color(c(&k.text_secondary))),
        );
    } else if recent {
        let to_pin = path.clone();
        let gone = path;
        r = r
            .child(
                el().key(format!("{key}-pin"))
                    .role("button")
                    .label("Pin")
                    .size(18.0, 18.0)
                    .radius(4.0)
                    .center()
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| s.pin(to_pin.clone()))
                    .child(crate::icons::pin_icon(c(&k.text_secondary))),
            )
            .child(
                el().key(format!("{key}-remove"))
                    .role("button")
                    .label("Remove from Recents")
                    .size(18.0, 18.0)
                    .radius(4.0)
                    .center()
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| s.remove_recent(&gone))
                    .child(text("×").color(c(&k.text_secondary))),
            );
    }
    r
}

pub fn sidebar(s: &App) -> El {
    if !s.settings.show_sidebar {
        return el().key("sidebar-none");
    }
    let k = &s.theme.tokens;
    // Section headings: small, uppercase, muted, with room above, so they read as labels
    // and not as rows.
    let head = |t: &str, first: bool| {
        col()
            .w_full()
            .px(8.0)
            .pt(if first { 4.0 } else { 16.0 })
            .pb(4.0)
            .child(
                text(t.to_uppercase())
                    .font(type_::SECTION)
                    .color(c(&k.text_muted)),
            )
    };
    let mut body = col().w_full().gap(1.0).px(6.0).py(6.0);
    if !s.settings.favorites.is_empty() {
        body = body.child(head("Pinned", true));
        for (i, p) in s.settings.favorites.iter().enumerate() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string());
            body = body.child(entry(s, format!("pin-{i}"), &name, p.clone(), Glyph::Pin));
        }
    }
    let visible_recents: Vec<PathBuf> = if s.settings.recents_limit > 0 {
        s.recents
            .iter()
            .filter(|p| !s.settings.favorites.contains(*p))
            .take(s.settings.recents_limit)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    if !visible_recents.is_empty() {
        body = body.child(head("Recents", s.settings.favorites.is_empty()));
        for (i, p) in visible_recents.iter().enumerate() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| p.display().to_string());
            body = body.child(entry(
                s,
                format!("recent-{i}"),
                &name,
                p.clone(),
                Glyph::Recent,
            ));
        }
    }
    body = body.child(head(
        "Places",
        s.settings.favorites.is_empty() && visible_recents.is_empty(),
    ));
    let home = home_dir();
    let (places, drive): (Vec<&Place>, Vec<&Place>) = s
        .places
        .iter()
        .partition(|p| p.path == home || (home.parent().is_some() && p.path.starts_with(&home)));
    for (i, p) in places.iter().enumerate() {
        let g = if p.path == home_dir() {
            Glyph::Home
        } else {
            Glyph::Folder
        };
        body = body.child(entry(s, format!("place-{i}"), &p.name, p.path.clone(), g));
    }
    if !drive.is_empty() {
        body = body.child(
            row()
                .w_full()
                .px(8.0)
                .pt(16.0)
                .pb(4.0)
                .items_center()
                .child(
                    text("DRIVES")
                        .font(type_::SECTION)
                        .color(c(&k.text_muted))
                        .grow(1.0),
                )
                .child(
                    el().key("drives-refresh")
                        .role("button")
                        .label("Refresh drives")
                        .size(18.0, 18.0)
                        .radius(4.0)
                        .center()
                        .hover_fill(c(&k.row_hover))
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut App| s.refresh_places())
                        .child(text("↻").font(type_::LABEL).color(c(&k.text_muted))),
                ),
        );
        for (i, p) in drive.iter().enumerate() {
            body = body.child(entry(
                s,
                format!("drive-{i}"),
                &p.name,
                p.path.clone(),
                Glyph::Drive,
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
                .w(s.sidebar_width())
                .h_full()
                .min_h(0.0)
                .fill(crate::glass::fill(
                    s,
                    &k.bg_window,
                    crate::glass::Surface::Sidebar,
                ))
                .backdrop_blur(crate::glass::blur(s))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .child(
            el().key("sidebar-divider")
                .role("separator")
                .label("Resize sidebar")
                .w(HANDLE)
                .h_full()
                .cursor(rune::Cursor::ResizeColumn)
                .center()
                .on_drag(
                    |s: &mut App, d: &mut rune::Drag, _: &mut rune::Tx| match d.phase {
                        rune::Phase::Down => d.data = s.sidebar_width(),
                        rune::Phase::Move => s.set_sidebar_width(d.data + d.dx),
                        rune::Phase::Up => {
                            s.set_sidebar_width(d.data + d.dx);
                            s.save_settings();
                        }
                    },
                )
                .child(el().w(1.0).h_full().fill(c(&k.border_subtle))),
        )
}
