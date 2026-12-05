//! The command palette and the settings screen. Both are modal layers over the window.

use crate::app::App;
use crate::commands::is_mac;
use crate::view::c;
use rune::tok::type_;
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, spacer, text, text_input};
use trailmix_commands::BUILTIN;
use trailmix_theme::Tokens;

const PALETTE_W: f32 = 560.0;
const PALETTE_ROW: f32 = 32.0;
const PALETTE_ROWS: usize = 10;

fn scrim(key: &str, window: (f32, f32)) -> El {
    el().key(key.to_string())
        .absolute(0.0, 0.0)
        .w(window.0)
        .h(window.1)
        .fill(
            rune::color::hex("#000000")
                .unwrap_or(rune::color::Color::TRANSPARENT)
                .alpha(0.45),
        )
}

fn chip(k: &Tokens, key: String, label: &str, active: bool, f: impl Fn(&mut App) + 'static) -> El {
    el().key(key)
        .role("button")
        .label(label.to_string())
        .h(28.0)
        .px(12.0)
        .radius(6.0)
        .center()
        .fill(if active {
            c(&k.accent)
        } else {
            c(&k.surface_hover)
        })
        .focusable(true)
        .on_press(f)
        .child(text(label.to_string()).color(if active {
            c(&k.accent_text)
        } else {
            c(&k.text)
        }))
}

// ---- command palette

pub fn palette(s: &App, window: (f32, f32)) -> El {
    let Some(p) = &s.overlays.palette else {
        return el();
    };
    let k = &s.theme.tokens;
    let x = ((window.0 - PALETTE_W) / 2.0).max(8.0);

    // Show a window of the results that keeps the highlighted one in view.
    let start = p
        .sel
        .saturating_sub(PALETTE_ROWS - 1)
        .min(p.items.len().saturating_sub(PALETTE_ROWS));
    let mut list = col().w_full().padding(4.0);
    for (i, item) in p.items.iter().enumerate().skip(start).take(PALETTE_ROWS) {
        let mut title = row().grow(1.0).items_center();
        // Matched letters are drawn in the accent colour.
        let chars: Vec<char> = item.title.chars().collect();
        let mut run = String::new();
        let mut run_hot = false;
        for (ci, ch) in chars.iter().enumerate() {
            let hot = item.at.contains(&ci);
            if hot != run_hot && !run.is_empty() {
                title = title.child(text(std::mem::take(&mut run)).color(if run_hot {
                    c(&k.accent)
                } else {
                    c(&k.text)
                }));
            }
            run_hot = hot;
            run.push(*ch);
        }
        if !run.is_empty() {
            title = title.child(text(run).color(if run_hot { c(&k.accent) } else { c(&k.text) }));
        }
        let mut r = row()
            .key(format!("palette-row-{i}"))
            .role("option")
            .label(item.title.clone())
            .w_full()
            .h(PALETTE_ROW)
            .px(10.0)
            .radius(5.0)
            .items_center()
            .gap(8.0)
            .child(title);
        if !item.keys.is_empty() {
            r = r.child(text(item.keys.clone()).color(c(&k.text_muted)));
        }
        if i == p.sel {
            r = r.fill(c(&k.surface_hover));
        }
        list = list.child(r.on_press(move |s: &mut App| s.palette_run_at(i)));
    }
    if p.items.is_empty() {
        list = list.child(
            el().h(PALETTE_ROW)
                .px(10.0)
                .items_center()
                .child(text("No matching command").color(c(&k.text_muted))),
        );
    }
    let input = text_input(&p.query, type_::BODY)
        .key("palette-input")
        .label("Command")
        .single_line()
        .autofocus()
        .w_full()
        .on_edit(|s: &mut App| &mut s.overlays.palette.as_mut().expect("palette open").query)
        .on_input_key(|s: &mut App, ev: &KeyEvent, _: &mut Tx| match ev.key {
            Key::Down => {
                s.palette_move(1);
                true
            }
            Key::Up => {
                s.palette_move(-1);
                true
            }
            Key::Escape => {
                s.close_palette();
                true
            }
            _ => false,
        })
        .on_submit(|s: &mut App, _| s.palette_run());
    let panel = col()
        .key("palette")
        .role("dialog")
        .label("Command palette")
        .absolute(x, 70.0)
        .w(PALETTE_W.min(window.0 - 16.0))
        .radius(10.0)
        .fill(c(&k.surface))
        .border(1.0, c(&k.border))
        .child(el().w_full().px(14.0).py(10.0).child(input))
        .child(el().w_full().h(1.0).fill(c(&k.border)))
        .child(list);
    scrim("palette-layer", window)
        .modal(true, |s: &mut App| s.close_palette())
        .child(panel)
}

// ---- settings

pub fn settings(s: &App, window: (f32, f32)) -> El {
    let Some(ui) = &s.overlays.settings else {
        return el();
    };
    let k = &s.theme.tokens;
    let (w, h) = (
        (window.0 - 32.0).clamp(320.0, 720.0),
        (window.1 - 48.0).clamp(240.0, 600.0),
    );
    let (x, y) = ((window.0 - w) / 2.0, (window.1 - h) / 2.0);

    let heading = |t: &str| text(t.to_string()).color(c(&k.text_muted));
    let dark = s.theme.id == "trailmix-dark";
    let appearance = col()
        .w_full()
        .gap(8.0)
        .child(heading("Appearance"))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(text("Theme").color(c(&k.text)).w(160.0))
                .child(chip(k, "theme-dark".into(), "Dark", dark, |s| {
                    s.set_theme_by_id("trailmix-dark")
                }))
                .child(chip(k, "theme-light".into(), "Light", !dark, |s| {
                    s.set_theme_by_id("trailmix-light")
                })),
        )
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(text("Hidden files").color(c(&k.text)).w(160.0))
                .child(chip(
                    k,
                    "hidden-on".into(),
                    "Show",
                    s.settings.show_hidden_files,
                    |s| s.set_default_hidden(true),
                ))
                .child(chip(
                    k,
                    "hidden-off".into(),
                    "Hide",
                    !s.settings.show_hidden_files,
                    |s| s.set_default_hidden(false),
                )),
        );

    let mut rows = col().w_full().gap(2.0);
    let all: Vec<(String, String)> = BUILTIN
        .iter()
        .map(|c| (c.id.to_string(), c.title.to_string()))
        .chain(
            s.extra_commands
                .iter()
                .map(|e| (e.id.clone(), e.title.clone())),
        )
        .collect();
    for (id, title) in all {
        let recording = ui.recording.as_deref() == Some(id.as_str());
        let chords = s.keymap.chords_for(&id);
        let shown = if recording {
            "Press the new shortcut… (Esc cancels)".to_string()
        } else if chords.is_empty() {
            "—".to_string()
        } else {
            chords
                .iter()
                .map(|c| c.display(is_mac()))
                .collect::<Vec<_>>()
                .join("  ·  ")
        };
        let (a, b, d) = (id.clone(), id.clone(), id.clone());
        rows = rows.child(
            row()
                .key(format!("shortcut-{id}"))
                .w_full()
                .h(34.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .child(text(title).color(c(&k.text)).grow(1.0))
                .child(text(shown).color(if recording {
                    c(&k.accent)
                } else {
                    c(&k.text_muted)
                }))
                .child(chip(
                    k,
                    format!("rec-{id}"),
                    "Change",
                    recording,
                    move |s| s.start_recording(&a),
                ))
                .child(chip(k, format!("reset-{id}"), "Reset", false, move |s| {
                    s.reset_shortcut(&b)
                }))
                .child(chip(k, format!("clear-{id}"), "Clear", false, move |s| {
                    s.clear_shortcut(&d)
                })),
        );
    }
    let mut problems = col().w_full().gap(2.0);
    for p in &s.keymap.problems {
        problems = problems.child(text(p.clone()).color(c(&k.danger)));
    }

    let panel = col()
        .key("settings")
        .role("dialog")
        .label("Settings")
        .absolute(x, y)
        .w(w)
        .h(h)
        .padding(16.0)
        .gap(12.0)
        .radius(10.0)
        .fill(c(&k.surface))
        .border(1.0, c(&k.border))
        .child(
            row()
                .w_full()
                .items_center()
                .child(text("Settings").color(c(&k.text)))
                .child(spacer())
                .child(chip(k, "settings-close".into(), "Close", false, |s| {
                    s.close_settings()
                })),
        )
        .child(appearance)
        .child(plugins_section(s))
        .child(heading("Shortcuts"))
        .child(
            col()
                .key("shortcuts-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rows),
        )
        .child(problems);
    scrim("settings-layer", window)
        .modal(true, |s: &mut App| s.close_settings())
        .child(panel)
}

// ---- search

/// The bar under the toolbar. Empty (and free) while search is closed.
pub fn search_bar(s: &App) -> El {
    let Some(f) = &s.search else { return el() };
    let k = &s.theme.tokens;
    let status = if f.running {
        "Searching…".to_string()
    } else if let Some(end) = &f.end {
        match (f.hits.len(), end.truncated) {
            (0, _) => "No matches".to_string(),
            (n, true) => format!("{n}+ matches (narrow the search)"),
            (n, false) => format!("{n} match{}", if n == 1 { "" } else { "es" }),
        }
    } else {
        String::new()
    };
    row()
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .fill(c(&k.surface))
        .child(text("Search").color(c(&k.text_muted)))
        .child(
            text_input(&f.query, type_::BODY)
                .key("search-input")
                .label("Search")
                .single_line()
                .autofocus()
                .grow(1.0)
                .on_edit(|s: &mut App| &mut s.search.as_mut().expect("search open").query)
                .on_input_key(|s: &mut App, ev: &KeyEvent, _: &mut Tx| {
                    if ev.key == Key::Escape {
                        s.close_search();
                        return true;
                    }
                    false
                })
                .on_submit(|s: &mut App, _| s.open_hit(0)),
        )
        .child(chip(
            k,
            "search-deep".into(),
            "Include subfolders",
            f.deep,
            {
                let deep = f.deep;
                move |s| s.set_search_deep(!deep)
            },
        ))
        .child(text(status).color(c(&k.text_muted)))
        .child(chip(k, "search-close".into(), "Close", false, |s| {
            s.close_search()
        }))
}

const HIT_ROW: f32 = 30.0;

/// Matches from the subfolder walk, shown over the list.
pub fn search_results(s: &App) -> El {
    let Some(f) = &s.search else { return el() };
    if !f.deep || (f.hits.is_empty() && !f.running) {
        return el();
    }
    let k = &s.theme.tokens;
    let mut list = col().w_full().padding(4.0);
    for (i, h) in f.hits.iter().enumerate() {
        let name = h
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let place = h
            .path
            .parent()
            .and_then(|p| p.strip_prefix(&f.root).ok())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        list = list.child(
            row()
                .key(format!("hit-{i}"))
                .role("option")
                .label(name.clone())
                .w_full()
                .h(HIT_ROW)
                .px(10.0)
                .gap(10.0)
                .radius(5.0)
                .items_center()
                .focusable(true)
                .on_press(move |s: &mut App| s.open_hit(i))
                .child(text(if h.is_dir { "▸" } else { " " }).color(c(&k.accent)))
                .child(text(name).color(c(&k.text)))
                .child(text(place).color(c(&k.text_muted))),
        );
    }
    col()
        .key("search-results")
        .w_full()
        .h((HIT_ROW * 8.0 + 8.0).min(HIT_ROW * f.hits.len().max(1) as f32 + 8.0))
        .fill(c(&k.surface))
        .border(1.0, c(&k.border))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

fn plugins_section(s: &App) -> El {
    let k = &s.theme.tokens;
    let mut sec = col()
        .w_full()
        .gap(6.0)
        .child(text("Plugins".to_string()).color(c(&k.text_muted)));
    let infos = s.plugins.as_ref().map(|h| h.info()).unwrap_or_default();
    if infos.is_empty() && s.plugin_problems.is_empty() {
        sec = sec.child(
            text(format!(
                "None installed. Put plugins in {}",
                s.plugins_dir().display()
            ))
            .color(c(&k.text_muted)),
        );
    }
    for p in infos {
        use trailmix_plugin::Status;
        let status = match &p.status {
            Status::Unloaded if p.enabled => "not loaded yet".to_string(),
            Status::Unloaded => "off".to_string(),
            Status::Running => "running".to_string(),
            Status::Failed(e) => format!("last call failed: {e}"),
            Status::Tripped(e) => format!("switched off: {e}"),
        };
        let perms = if p.permissions.is_empty() {
            "no permissions".to_string()
        } else {
            p.permissions.join(", ")
        };
        let id = p.id.clone();
        let on = p.enabled;
        sec = sec.child(
            row()
                .key(format!("plugin-{}", p.id))
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .child(text(format!("{} {}", p.name, p.version)).color(c(&k.text)))
                        .child(text(format!("{status} · {perms}")).color(c(&k.text_muted))),
                )
                .child(chip(
                    k,
                    format!("plugin-toggle-{}", p.id),
                    if on { "On" } else { "Off" },
                    on,
                    move |s| s.set_plugin_enabled(&id, !on),
                )),
        );
    }
    for e in &s.plugin_problems {
        sec = sec.child(text(e.clone()).color(c(&k.danger)));
    }
    sec
}
