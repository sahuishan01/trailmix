//! The command palette and the settings screen. Both are modal layers over the window.

use crate::app::App;
use crate::commands::is_mac;
use crate::ui::{Seg, form_row};
use crate::view::c;
use rune::tok::type_;
use rune::{Cursor, El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, spacer, text, text_input};
use trailmix_commands::{BUILTIN, fuzzy};
use trailmix_core::group::GroupBy;
use trailmix_core::{SortDir, SortKey};
use trailmix_theme::Tokens;

const PALETTE_W: f32 = 560.0;
const PALETTE_ROW: f32 = 32.0;
const PALETTE_ROWS: usize = 10;

pub(crate) fn scrim(s: &App, key: &str, window: (f32, f32)) -> El {
    el().key(key.to_string())
        .absolute(0.0, 0.0)
        .w(window.0)
        .h(window.1)
        .fill(crate::glass::scrim_color(s))
}

/// A grouped card inside a dialog: one step smaller in radius than the dialog (14 → 10).
fn card(k: &Tokens, inner: El) -> El {
    col()
        .w_full()
        .padding(16.0)
        .radius(10.0)
        .fill(c(&k.row_zebra))
        .border(1.0, c(&k.border_subtle))
        .child(inner)
}

/// A compact secondary button for rows and headers.
pub(crate) fn small_chip(
    k: &Tokens,
    key: String,
    label: &str,
    active: bool,
    f: impl Fn(&mut App) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label.to_string())
        .h(24.0)
        .px(10.0)
        .radius(5.0)
        .center()
        .fill(if active {
            c(&k.accent)
        } else {
            c(&k.bg_recessed)
        })
        .border(1.0, c(&k.border_subtle))
        .hover_fill(if active {
            c(&k.accent)
        } else {
            c(&k.row_hover)
        })
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(f)
        .child(text(label.to_string()).font(type_::LABEL).color(if active {
            c(&k.accent_text)
        } else {
            c(&k.text_primary)
        }))
}

pub(crate) fn chip(
    k: &Tokens,
    key: String,
    label: &str,
    active: bool,
    f: impl Fn(&mut App) + 'static,
) -> El {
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
            c(&k.bg_recessed)
        })
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(f)
        .child(text(label.to_string()).color(if active {
            c(&k.accent_text)
        } else {
            c(&k.text_primary)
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
                    c(&k.text_primary)
                }));
            }
            run_hot = hot;
            run.push(*ch);
        }
        if !run.is_empty() {
            title = title.child(text(run).color(if run_hot {
                c(&k.accent)
            } else {
                c(&k.text_primary)
            }));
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
            r = r.child(text(item.keys.clone()).color(c(&k.text_secondary)));
        }
        if i == p.sel {
            r = r.fill(c(&k.bg_recessed));
        }
        list = list.child(
            r.cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.palette_run_at(i)),
        );
    }
    if p.items.is_empty() {
        list = list.child(
            el().h(PALETTE_ROW)
                .px(10.0)
                .items_center()
                .child(text("No matching command").color(c(&k.text_secondary))),
        );
    }
    let input = crate::view::ink(text_input(&p.query, type_::BODY), k)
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
        .radius(14.0)
        .fill(crate::glass::fill(
            s,
            &k.bg_elevated,
            crate::glass::Surface::Elevated,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .child(el().w_full().px(14.0).py(10.0).child(input))
        .child(el().w_full().h(1.0).fill(c(&k.border_subtle)))
        .child(list);
    let panel = crate::glass::float(s, panel, 14.0, PALETTE_W.min(window.0 - 16.0));
    scrim(s, "palette-layer", window)
        .modal(true, |s: &mut App| s.close_palette())
        .child(panel)
}

// ---- settings

fn settings_hit(q: &str, label: &str) -> bool {
    q.is_empty() || fuzzy(q, label).is_some()
}

fn settings_onoff(
    k: &Tokens,
    on_key: &str,
    off_key: &str,
    on: bool,
    set: fn(&mut App, bool),
) -> El {
    crate::ui::segmented(
        k,
        vec![
            Seg::new(on_key, "On", on, move |s| set(s, true)),
            Seg::new(off_key, "Off", !on, move |s| set(s, false)),
        ],
    )
}

fn settings_appearance_card(s: &App, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
    let show_theme = settings_hit(q, "Theme appearance colors");
    let show_anim = settings_hit(q, "Animation speed motion slow fast off");
    let show_glass = settings_hit(q, "Glass effect blur translucent frosted");
    let show_material = settings_hit(q, "Window material mica acrylic blur transparent backdrop");
    let show_tint = settings_hit(q, "Color rows size date modified tint shade zebra");
    if !(show_theme || show_glass || show_material || show_anim || show_tint) {
        return None;
    }
    let mut appearance = col()
        .w_full()
        .gap(4.0)
        .child(crate::ui::section_label(k, "Appearance"));
    if show_theme {
        // Every theme is a swatch painted in its own colours, wrapped over as many rows as fit.
        let mut grid = row().w_full().gap(8.0).flex_wrap();
        for t in s.all_themes() {
            let id = t.id.clone();
            let chosen = s.theme.id == t.id;
            let tk = &t.tokens;
            grid = grid.child(
                el().key(format!("theme-{}", t.id))
                    .role("button")
                    .label(t.name.clone())
                    .w(148.0)
                    .h(42.0)
                    .px(10.0)
                    .gap(8.0)
                    .radius(10.0)
                    .items_center()
                    .fill(c(&tk.bg_primary))
                    .border(
                        if chosen { 2.0 } else { 1.0 },
                        if chosen {
                            c(&k.accent)
                        } else {
                            c(&k.border_strong)
                        },
                    )
                    .focusable(true)
                    .cursor(rune::Cursor::Pointer)
                    .on_press(move |s: &mut App| s.set_theme_by_id(&id))
                    .child(el().size(14.0, 14.0).radius(7.0).fill(c(&tk.accent)))
                    .child(
                        text(t.name.clone())
                            .font(type_::LABEL)
                            .color(c(&tk.text_primary))
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    ),
            );
        }
        appearance = appearance.child(
            col()
                .w_full()
                .gap(8.0)
                .child(text("Theme").color(c(&k.text_primary)))
                .child(grid)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(chip(
                            k,
                            "theme-customize".into(),
                            "Edit colours…",
                            false,
                            |s| s.open_theme_editor(),
                        ))
                        .child(chip(
                            k,
                            "theme-open-folder".into(),
                            "Themes folder",
                            false,
                            |s| s.open_themes_folder(),
                        )),
                ),
        );
    }
    if show_anim {
        let opts = [
            ("Off", 0.0),
            ("Normal", 1.0),
            ("Fast", 2.0),
            ("Faster", 4.0),
        ]
        .into_iter()
        .map(|(label, v)| {
            Seg::new(
                format!("anim-{label}"),
                label,
                (s.settings.animation_speed - v).abs() < 0.01,
                move |s| s.set_animation_speed(v),
            )
        })
        .collect();
        appearance = appearance.child(form_row(k, "Animations", crate::ui::segmented(k, opts)));
    }
    if show_glass {
        appearance = appearance.child(form_row(
            k,
            "Glass effect",
            settings_onoff(k, "glass-on", "glass-off", s.settings.glass, |s, v| {
                s.set_glass(v)
            }),
        ));
    }
    if show_material {
        let opts = [
            ("none", "None"),
            ("mica", "Mica"),
            ("mica-alt", "Mica Alt"),
            ("acrylic", "Acrylic"),
            ("blur", "Blur"),
        ]
        .into_iter()
        .map(|(id, label)| {
            let ok = trailmix_material::support(s.os, trailmix_material::Kind::parse(id))
                != trailmix_material::Support::No;
            Seg::new(
                format!("material-{id}"),
                label,
                s.settings.window_material == id,
                move |s| s.set_window_material(id),
            )
            .enabled(ok)
        })
        .collect();
        appearance = appearance
            .child(form_row(k, "Window", crate::ui::segmented(k, opts)))
            .child(
                row().w_full().child(el().w(162.0)).child(
                    text("Window material: Mica needs Windows 11; Acrylic and Blur work on Windows 10/11; Blur also works on Wayland compositors with blur. Unsupported modes fall back cleanly.")
                        .font(type_::LABEL)
                        .color(c(&k.text_muted))
                        .wrap()
                        .grow(1.0),
                ),
            )
            .child(
                row().w_full().child(el().w(162.0)).child(
                    text(format!(
                        "This system: {:?} · {} · window reports {:?} · focused {}",
                        s.os,
                        trailmix_material::status(),
                        s.seen_backdrop.get(),
                        s.focused
                    ))
                    .font(type_::LABEL)
                    .color(c(&k.text_muted))
                    .wrap()
                    .grow(1.0),
                ),
            )
            .child(form_row(
                k,
                "Surface opacity",
                crate::ui::stepper(
                    k,
                    "opacity",
                    format!("{}%", s.settings.surface_opacity),
                    Box::new(|s| s.step_surface_opacity(-5)),
                    Box::new(|s| s.step_surface_opacity(5)),
                ),
            ))
            .child(form_row(
                k,
                "Tint strength",
                crate::ui::stepper(
                    k,
                    "tint-strength",
                    format!("{}%", s.settings.tint_strength),
                    Box::new(|s| s.step_tint_strength(-10)),
                    Box::new(|s| s.step_tint_strength(10)),
                ),
            ))
            .child(
                row().w_full().child(el().w(162.0)).child(
                    text("Lower opacity lets more of the window material show through the panels. Tint strength darkens or lightens the Windows 10 blur and acrylic.")
                        .font(type_::LABEL)
                        .color(c(&k.text_muted))
                        .wrap()
                        .grow(1.0),
                ),
            );
    }
    if show_tint {
        appearance = appearance.child(form_row(
            k,
            "Row colours",
            settings_onoff(
                k,
                "tint-on",
                "tint-off",
                s.settings.color_code_rows,
                |s, v| s.set_color_rows(v),
            ),
        ));
    }
    Some(appearance)
}

fn settings_files_card(s: &App, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
    let show_hidden = settings_hit(q, "Hidden files show hide dotfiles");
    let show_view = settings_hit(q, "View default list grid thumbnails icons folders");
    let show_sort = settings_hit(
        q,
        "Sort order default folders name size modified type ascending descending",
    );
    let show_group = settings_hit(q, "Group default folders heading type date size name");
    let show_fsize = settings_hit(q, "Folder sizes measure size column folders");
    let show_side = settings_hit(q, "Sidebar places drives pinned favourites");
    let show_prev = settings_hit(q, "Preview pane show hide side panel");
    if !(show_hidden
        || show_view
        || show_sort
        || show_group
        || show_fsize
        || show_side
        || show_prev)
    {
        return None;
    }
    let mut files_card = col()
        .w_full()
        .gap(4.0)
        .child(crate::ui::section_label(k, "Files & Layout"));
    if show_hidden {
        files_card = files_card.child(form_row(
            k,
            "Hidden files",
            crate::ui::segmented(
                k,
                vec![
                    Seg::new("hidden-on", "Show", s.settings.show_hidden_files, |s| {
                        s.set_default_hidden(true)
                    }),
                    Seg::new("hidden-off", "Hide", !s.settings.show_hidden_files, |s| {
                        s.set_default_hidden(false)
                    }),
                ],
            ),
        ));
    }
    if show_sort {
        let cur = s.global_view();
        let opts = [
            (SortKey::Name, "Name"),
            (SortKey::Size, "Size"),
            (SortKey::Modified, "Modified"),
            (SortKey::Kind, "Type"),
        ]
        .into_iter()
        .map(|(key, label)| {
            let desc = cur.0.dir == SortDir::Desc;
            Seg::new(
                format!("defsort-{}", key.id()),
                label,
                cur.0.key == key,
                move |s| s.set_default_sort(key, desc),
            )
        })
        .collect();
        let key = cur.0.key;
        files_card = files_card
            .child(form_row(
                k,
                "Sort folders by",
                crate::ui::segmented(k, opts),
            ))
            .child(form_row(
                k,
                "Order",
                crate::ui::segmented(
                    k,
                    vec![
                        Seg::new(
                            "deforder-asc",
                            "Ascending",
                            cur.0.dir == SortDir::Asc,
                            move |s| s.set_default_sort(key, false),
                        ),
                        Seg::new(
                            "deforder-desc",
                            "Descending",
                            cur.0.dir == SortDir::Desc,
                            move |s| s.set_default_sort(key, true),
                        ),
                    ],
                ),
            ));
    }
    if show_group {
        let cur = s.global_view().1;
        let opts = GroupBy::ALL
            .into_iter()
            .map(|g| {
                Seg::new(
                    format!("defgroup-{}", g.id()),
                    g.label(),
                    cur == g,
                    move |s| s.set_default_group(g),
                )
            })
            .collect();
        files_card = files_card
            .child(form_row(k, "Group folders by", crate::ui::segmented(k, opts)))
            .child(
                row().w_full().child(el().w(162.0)).child(
                    text("The default for every folder. Changing sorting or grouping inside a folder applies to that folder only; \"Reset this folder's sorting and grouping\" in the command palette returns it to these.")
                        .font(type_::LABEL)
                        .color(c(&k.text_muted))
                        .wrap()
                        .grow(1.0),
                ),
            );
    }
    if show_side {
        files_card = files_card.child(form_row(
            k,
            "Sidebar",
            settings_onoff(
                k,
                "sidebar-on",
                "sidebar-off",
                s.settings.show_sidebar,
                |s, v| s.set_sidebar(v),
            ),
        ));
    }
    if show_fsize {
        files_card = files_card.child(form_row(
            k,
            "Folder sizes",
            settings_onoff(
                k,
                "fsize-on",
                "fsize-off",
                s.settings.show_folder_sizes,
                |s, v| s.set_show_folder_sizes(v),
            ),
        ));
    }
    if show_view {
        files_card = files_card.child(form_row(
            k,
            "Default folder view",
            crate::ui::segmented(
                k,
                vec![
                    Seg::new(
                        "view-list",
                        "List",
                        s.settings.default_view != "grid",
                        |s| s.set_default_view(false),
                    ),
                    Seg::new(
                        "view-grid",
                        "Grid",
                        s.settings.default_view == "grid",
                        |s| s.set_default_view(true),
                    ),
                ],
            ),
        ));
    }
    if show_prev {
        files_card = files_card.child(form_row(
            k,
            "Preview pane",
            settings_onoff(
                k,
                "preview-on",
                "preview-off",
                s.settings.show_preview,
                |s, v| s.set_preview(v),
            ),
        ));
    }
    Some(files_card)
}

fn settings_perf_card(s: &App, q: &str) -> Option<El> {
    if !settings_hit(
        q,
        "Performance overlay cpu gpu memory ram hud interval stats",
    ) {
        return None;
    }
    let k = &s.theme.tokens;
    Some(
        col()
            .w_full()
            .gap(4.0)
            .child(crate::ui::section_label(k, "Performance HUD"))
            .child(form_row(
                k,
                "Performance HUD",
                settings_onoff(k, "perf-on", "perf-off", s.settings.perf_overlay, |s, v| {
                    s.set_perf_overlay(v)
                }),
            ))
            .child(form_row(
                k,
                "HUD: CPU",
                settings_onoff(
                    k,
                    "perf-cpu-on",
                    "perf-cpu-off",
                    s.settings.perf_show_cpu,
                    |s, v| {
                        s.settings.perf_show_cpu = v;
                        s.sync_native_perf_hud();
                        s.save_settings();
                    },
                ),
            ))
            .child(form_row(
                k,
                "HUD: GPU VRAM",
                settings_onoff(
                    k,
                    "perf-gpu-on",
                    "perf-gpu-off",
                    s.settings.perf_show_gpu,
                    |s, v| {
                        s.settings.perf_show_gpu = v;
                        s.sync_native_perf_hud();
                        s.save_settings();
                    },
                ),
            ))
            .child(form_row(
                k,
                "HUD: Memory",
                settings_onoff(
                    k,
                    "perf-mem-on",
                    "perf-mem-off",
                    s.settings.perf_show_mem,
                    |s, v| {
                        s.settings.perf_show_mem = v;
                        s.sync_native_perf_hud();
                        s.save_settings();
                    },
                ),
            ))
            .child(form_row(
                k,
                "HUD interval",
                crate::ui::stepper(
                    k,
                    "perf-interval",
                    format!("{} ms", s.settings.perf_interval_ms),
                    Box::new(|s| s.step_perf_interval(-250)),
                    Box::new(|s| s.step_perf_interval(250)),
                ),
            )),
    )
}

fn settings_web_card(s: &App, q: &str) -> Option<El> {
    if !settings_hit(q, "Web browser persist tabs history session") {
        return None;
    }
    let k = &s.theme.tokens;
    Some(
        col()
            .w_full()
            .gap(4.0)
            .child(crate::ui::section_label(k, "Web Browser"))
            .child(form_row(
                k,
                "Persist tabs",
                settings_onoff(
                    k,
                    "web-persist-on",
                    "web-persist-off",
                    s.settings.web_persist_tabs,
                    |s, v| {
                        s.settings.web_persist_tabs = v;
                        s.save_settings();
                    },
                ),
            ))
            .child(form_row(
                k,
                "Keep history",
                settings_onoff(
                    k,
                    "web-history-on",
                    "web-history-off",
                    s.settings.web_persist_history,
                    |s, v| {
                        s.settings.web_persist_history = v;
                        if !v {
                            trailmix_webview::clear_browsing_data(&s.plugins_dir().join("web"));
                        }
                        s.save_settings();
                    },
                ),
            )),
    )
}

fn settings_startup_card(s: &App, ui: &crate::commands::SettingsUi, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
    let show_autostart = settings_hit(q, "Start on login boot autostart startup windows");
    let show_start_hidden = settings_hit(q, "Start hidden in tray minimized background login");
    let show_restore = settings_hit(q, "Restore last tabs session startup reopen");
    let show_bg = settings_hit(
        q,
        "Keep running in background tray hide fast open resident memory",
    );
    let show_ghk = settings_hit(q, "Global hotkey open shortcut wake tray ctrl alt");
    if !(show_autostart || show_start_hidden || show_restore || show_bg || show_ghk) {
        return None;
    }
    let mut startup_card = col()
        .w_full()
        .gap(4.0)
        .child(crate::ui::section_label(k, "Startup & Background"));
    if show_autostart {
        startup_card = startup_card.child(form_row(
            k,
            "Start on login",
            settings_onoff(
                k,
                "autostart-on",
                "autostart-off",
                s.settings.auto_start,
                |s, v| s.set_auto_start(v),
            ),
        ));
    }
    if show_start_hidden {
        startup_card = startup_card.child(form_row(
            k,
            "Start hidden in tray",
            settings_onoff(
                k,
                "start-hidden-on",
                "start-hidden-off",
                s.settings.start_in_background,
                |s, v| s.set_start_in_background(v),
            ),
        ));
    }
    if show_restore {
        startup_card = startup_card.child(form_row(
            k,
            "Restore last tabs",
            settings_onoff(
                k,
                "restore-tabs-on",
                "restore-tabs-off",
                s.settings.restore_session,
                |s, v| {
                    s.settings.restore_session = v;
                    s.save_settings();
                },
            ),
        ));
    }
    if show_bg {
        startup_card = startup_card.child(form_row(
            k,
            "Keep running in background",
            settings_onoff(
                k,
                "bg-keep-on",
                "bg-keep-off",
                s.settings.keep_in_background,
                |s, v| {
                    s.settings.keep_in_background = v;
                    s.sync_tray();
                    s.save_settings();
                },
            ),
        ));
    }
    if show_ghk {
        let recording = ui.recording.as_deref() == Some(crate::commands::GLOBAL_HOTKEY_ID);
        let label_el = if recording {
            text("Press a shortcut… (Esc cancels)").color(c(&k.accent))
        } else if s.settings.global_hotkey.trim().is_empty() {
            text("Off").color(c(&k.text_muted))
        } else if let Ok(ch) = trailmix_commands::Chord::parse(&s.settings.global_hotkey) {
            crate::ui::keycap(k, &ch.display(is_mac()))
        } else {
            text(s.settings.global_hotkey.clone()).color(c(&k.text_primary))
        };
        startup_card = startup_card.child(form_row(
            k,
            "Global open hotkey",
            row()
                .gap(6.0)
                .items_center()
                .child(label_el)
                .child(small_chip(
                    k,
                    "global-hotkey-record".into(),
                    if recording { "Listening…" } else { "Change" },
                    recording,
                    |s| s.start_recording(crate::commands::GLOBAL_HOTKEY_ID),
                ))
                .child(small_chip(
                    k,
                    "global-hotkey-reset".into(),
                    "Reset",
                    false,
                    |s| s.reset_shortcut(crate::commands::GLOBAL_HOTKEY_ID),
                ))
                .child(small_chip(
                    k,
                    "global-hotkey-clear".into(),
                    "Clear",
                    false,
                    |s| s.clear_shortcut(crate::commands::GLOBAL_HOTKEY_ID),
                )),
        ));
        if let Some(err) = &s.hotkey_error {
            startup_card = startup_card.child(
                row().w_full().child(el().w(162.0)).child(
                    text(err.clone())
                        .font(type_::LABEL)
                        .color(c(&k.danger_text))
                        .wrap()
                        .grow(1.0),
                ),
            );
        }
    }
    Some(startup_card)
}

fn settings_tabbar_card(s: &App, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
    let show_tb_pos = settings_hit(q, "Tab bar position top bottom left right vertical side");
    let show_tb_vis = settings_hit(q, "Tab bar visibility always multiple auto hide hidden");
    let show_tb_size = settings_hit(q, "Tab bar size height width compact normal large");
    if !(show_tb_pos || show_tb_vis || show_tb_size) {
        return None;
    }
    let mut tabbar_card = col()
        .w_full()
        .gap(4.0)
        .child(crate::ui::section_label(k, "Tab Bar"));
    if show_tb_pos {
        let cur = s.settings.tab_bar_position.as_str();
        let opts = [
            ("top", "Top"),
            ("bottom", "Bottom"),
            ("left", "Left"),
            ("right", "Right"),
        ]
        .into_iter()
        .map(|(val, label)| {
            Seg::new(format!("tb-pos-{val}"), label, cur == val, move |s| {
                s.settings.tab_bar_position = val.into();
                s.save_settings();
            })
        })
        .collect();
        tabbar_card = tabbar_card.child(form_row(k, "Position", crate::ui::segmented(k, opts)));
    }
    if show_tb_vis {
        let cur = s.settings.tab_bar_visibility.as_str();
        let opts = [
            ("always", "Always"),
            ("multiple", "Multiple"),
            ("hidden", "Hidden"),
        ]
        .into_iter()
        .map(|(val, label)| {
            Seg::new(format!("tb-vis-{val}"), label, cur == val, move |s| {
                s.settings.tab_bar_visibility = val.into();
                s.save_settings();
            })
        })
        .collect();
        tabbar_card = tabbar_card.child(form_row(k, "Visibility", crate::ui::segmented(k, opts)));
    }
    if show_tb_size {
        let cur = s.settings.tab_bar_size.as_str();
        let opts = [
            ("compact", "Compact"),
            ("normal", "Normal"),
            ("large", "Large"),
        ]
        .into_iter()
        .map(|(val, label)| {
            Seg::new(format!("tb-size-{val}"), label, cur == val, move |s| {
                s.settings.tab_bar_size = val.into();
                s.save_settings();
            })
        })
        .collect();
        tabbar_card = tabbar_card.child(form_row(k, "Size", crate::ui::segmented(k, opts)));
    }
    Some(tabbar_card)
}

fn settings_recents_card(s: &App, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
    let show_recents_limit = settings_hit(
        q,
        "Recents recent folders history count limit max entries off",
    );
    let show_recents_clear = settings_hit(q, "Clear recents recent folders history reset");
    if !(show_recents_limit || show_recents_clear) {
        return None;
    }
    let mut recents_card = col()
        .w_full()
        .gap(4.0)
        .child(crate::ui::section_label(k, "Recents"));
    if show_recents_limit {
        let n = s.settings.recents_limit;
        recents_card = recents_card.child(form_row(
            k,
            "Max entries",
            crate::ui::stepper(
                k,
                "recents-limit",
                if n == 0 { "Off".into() } else { n.to_string() },
                Box::new(|s| s.step_recents_limit(-1)),
                Box::new(|s| s.step_recents_limit(1)),
            ),
        ));
    }
    if show_recents_clear {
        let count = s.recents.len();
        let label = if count == 0 {
            "Empty".into()
        } else {
            format!("Clear ({count})")
        };
        recents_card = recents_card.child(form_row(
            k,
            "History",
            small_chip(k, "recents-clear".into(), &label, false, |s| {
                s.clear_recents();
            }),
        ));
    }
    Some(recents_card)
}

fn settings_watcher_card(s: &App, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
    let show_watch_notify = settings_hit(
        q,
        "File watcher notify notifications modified changes status",
    );
    let show_watch_dirs = settings_hit(
        q,
        "Watch folders recursive desktop documents downloads monitor",
    );
    let show_watch_log = settings_hit(
        q,
        "Recent file activity watcher log events modified created removed",
    );
    if !(show_watch_notify || show_watch_dirs || show_watch_log) {
        return None;
    }
    let mut watcher_card = col()
        .w_full()
        .gap(6.0)
        .child(crate::ui::section_label(k, "File Watcher"));
    if show_watch_notify {
        watcher_card = watcher_card.child(form_row(
            k,
            "Change notices",
            settings_onoff(
                k,
                "watch-notify-on",
                "watch-notify-off",
                s.settings.notify_file_changes,
                |s, v| s.set_notify_file_changes(v),
            ),
        ));
    }
    if show_watch_dirs {
        let home = crate::app::home_dir();
        let mut presets = row().gap(6.0).flex_wrap().items_center();
        for name in ["Desktop", "Documents", "Downloads"] {
            let p = trailmix_core::places::plain(&home.join(name));
            if p.is_dir() {
                let active = s.settings.watch_folders.contains(&p);
                let toggle = p.clone();
                presets = presets.child(small_chip(
                    k,
                    format!("watch-preset-{}", name.to_lowercase()),
                    name,
                    active,
                    move |s| s.toggle_watch_folder(toggle.clone()),
                ));
            }
        }
        let cwd = trailmix_core::places::plain(s.explorer.active().path());
        let cwd_active = s.settings.watch_folders.contains(&cwd);
        let cwd_toggle = cwd.clone();
        presets = presets.child(small_chip(
            k,
            "watch-add-current".into(),
            if cwd_active {
                "Unwatch current"
            } else {
                "Watch current"
            },
            cwd_active,
            move |s| s.toggle_watch_folder(cwd_toggle.clone()),
        ));
        watcher_card = watcher_card
            .child(form_row(k, "Recursive folders", presets))
            .child(
                row().w_full().child(el().w(162.0)).child(
                    text("Open tabs are always watched for refreshes. Folders chosen here are also watched recursively for non-system file changes (excluding Windows system folders, .git, node_modules, target, and temp files).")
                        .font(type_::LABEL)
                        .color(c(&k.text_muted))
                        .wrap()
                        .grow(1.0),
                ),
            );
        if !s.settings.watch_folders.is_empty() {
            let mut list = col().w_full().gap(4.0);
            for (i, p) in s.settings.watch_folders.iter().enumerate() {
                let gone = p.clone();
                list = list.child(
                    row()
                        .w_full()
                        .px(8.0)
                        .py(4.0)
                        .radius(6.0)
                        .items_center()
                        .gap(8.0)
                        .fill(c(&k.bg_recessed))
                        .child(
                            text(p.display().to_string())
                                .font(type_::LABEL)
                                .color(c(&k.text_primary))
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(small_chip(
                            k,
                            format!("watch-rm-{i}"),
                            "Remove",
                            false,
                            move |s| s.toggle_watch_folder(gone.clone()),
                        )),
                );
            }
            watcher_card = watcher_card.child(list);
        }
    }
    if show_watch_log {
        let count = s.watch_log.len();
        watcher_card = watcher_card.child(form_row(
            k,
            "Recent activity",
            small_chip(
                k,
                "watch-log-clear".into(),
                &if count == 0 {
                    "Empty".into()
                } else {
                    format!("Clear ({count})")
                },
                false,
                |s| s.clear_watch_log(),
            ),
        ));
        if count > 0 {
            let mut log_col = col().w_full().gap(2.0);
            for (i, ev) in s.watch_log.iter().take(12).enumerate() {
                let name = ev
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ev.path.display().to_string());
                let go = ev.path.parent().unwrap_or(ev.path.as_path()).to_path_buf();
                log_col = log_col.child(
                    row()
                        .key(format!("watch-ev-{i}"))
                        .w_full()
                        .px(8.0)
                        .py(4.0)
                        .radius(6.0)
                        .gap(8.0)
                        .items_center()
                        .hover_fill(c(&k.row_hover))
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut App| {
                            s.close_settings();
                            s.dispatch(trailmix_explorer::Command::Navigate(go.clone()));
                        })
                        .child(text(ev.kind.label()).font(type_::LABEL).color(c(&k.accent)))
                        .child(
                            text(name)
                                .font(type_::LABEL)
                                .color(c(&k.text_primary))
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                );
            }
            watcher_card = watcher_card.child(log_col);
        }
    }
    Some(watcher_card)
}

fn settings_updates_card(s: &App, q: &str) -> Option<El> {
    if !settings_hit(
        q,
        "Version about updates check automatically github releases new prerelease builds",
    ) {
        return None;
    }
    let k = &s.theme.tokens;
    Some(
        col()
            .w_full()
            .gap(4.0)
            .child(crate::ui::section_label(k, "Updates & About"))
            .child(form_row(
                k,
                "Version",
                row()
                    .gap(10.0)
                    .items_center()
                    .child(
                        text(format!("Trailmix {}", trailmix_update::Version::current()))
                            .key("app-version")
                            .color(c(&k.text_primary)),
                    )
                    .child(small_chip(
                        k,
                        "check-updates".into(),
                        "Check now",
                        false,
                        |s| s.check_for_updates(true),
                    ))
                    .child(small_chip(
                        k,
                        "whats-new".into(),
                        "What's new",
                        false,
                        |s| s.open_whats_new(),
                    )),
            ))
            .child(form_row(
                k,
                "Check for updates",
                settings_onoff(
                    k,
                    "update-on",
                    "update-off",
                    s.settings.check_updates,
                    |s, v| s.set_check_updates(v),
                ),
            ))
            .child(form_row(
                k,
                "Check every (seconds)",
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        row()
                            .w(110.0)
                            .h(30.0)
                            .px(10.0)
                            .radius(6.0)
                            .items_center()
                            .fill(c(&k.bg_recessed))
                            .border(1.0, c(&k.border_subtle))
                            .child(
                                crate::view::ink(text_input(&s.interval_edit, type_::BODY), k)
                                    .key("update-interval")
                                    .label("Update check interval in seconds")
                                    .single_line()
                                    .w_full()
                                    .on_edit(|s: &mut App| &mut s.interval_edit),
                            ),
                    )
                    .child(small_chip(
                        k,
                        "update-interval-apply".into(),
                        "Apply",
                        false,
                        |s| s.commit_update_interval(),
                    )),
            ))
            .child(
                text("Whole seconds, 60 or more; 0 checks only at start. A random extra wait of up to a few seconds (in milliseconds, new each time) is added so installs do not all ask at once.")
                    .font(type_::LABEL)
                    .color(c(&k.text_muted)),
            )
            .child(form_row(
                k,
                "Download updates automatically",
                settings_onoff(
                    k,
                    "autodl-on",
                    "autodl-off",
                    s.settings.auto_download_updates,
                    |s, v| s.set_auto_download_updates(v),
                ),
            ))
            .child(form_row(
                k,
                "Include test builds",
                settings_onoff(
                    k,
                    "prerelease-on",
                    "prerelease-off",
                    s.settings.update_prereleases,
                    |s, v| s.set_update_prereleases(v),
                ),
            )),
    )
}

fn settings_shortcuts_card(s: &App, ui: &crate::commands::SettingsUi, q: &str) -> Option<El> {
    let k = &s.theme.tokens;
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
    let mut shown = 0;
    for (id, title) in all {
        let keys_text = s
            .keymap
            .chords_for(&id)
            .iter()
            .map(|c| c.display(is_mac()))
            .collect::<Vec<_>>()
            .join(" ");
        if !(settings_hit(q, &title)
            || settings_hit(q, &keys_text)
                && !q.is_empty()
                && keys_text.to_lowercase().contains(&q.to_lowercase()))
        {
            continue;
        }
        shown += 1;
        let recording = ui.recording.as_deref() == Some(id.as_str());
        let chords = s.keymap.chords_for(&id);
        let (a, b, d) = (id.clone(), id.clone(), id.clone());
        let keys = if recording {
            text("Press the new shortcut… (Esc cancels)").color(c(&k.accent))
        } else if chords.is_empty() {
            text("—").color(c(&k.text_muted))
        } else {
            let mut caps = row().gap(6.0).items_center();
            for ch in chords.iter() {
                caps = caps.child(crate::ui::keycap(k, &ch.display(is_mac())));
            }
            caps
        };
        rows = rows.child(
            row()
                .key(format!("shortcut-{id}"))
                .w_full()
                .h(36.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .child(text(title).color(c(&k.text_primary)).grow(1.0))
                .child(keys)
                .child(small_chip(
                    k,
                    format!("rec-{id}"),
                    "Change",
                    recording,
                    move |s| s.start_recording(&a),
                ))
                .child(small_chip(
                    k,
                    format!("reset-{id}"),
                    "Reset",
                    false,
                    move |s| s.reset_shortcut(&b),
                ))
                .child(small_chip(
                    k,
                    format!("clear-{id}"),
                    "Clear",
                    false,
                    move |s| s.clear_shortcut(&d),
                )),
        );
    }
    if shown == 0 && !q.is_empty() {
        return None;
    }
    Some(
        col()
            .w_full()
            .gap(6.0)
            .child(crate::ui::section_label(k, "Shortcuts"))
            .child(rows),
    )
}

pub fn settings(s: &App, window: (f32, f32)) -> El {
    let Some(ui) = &s.overlays.settings else {
        return el();
    };
    let k = &s.theme.tokens;
    let (w, h) = (
        (window.0 - 32.0).clamp(320.0, 860.0),
        (window.1 - 48.0).clamp(240.0, 620.0),
    );
    let (x, y) = crate::ui::dialog_origin(
        s,
        "settings",
        ((window.0 - w) / 2.0, (window.1 - h) / 2.0),
        (w, h),
        window,
    );

    let q = ui.query.text.trim().to_string();
    let searching = !q.is_empty();
    let active_sec = ui.section;
    let in_sec = |sec: crate::commands::SettingsSection| {
        searching || active_sec == crate::commands::SettingsSection::All || active_sec == sec
    };

    let mut problems = col().w_full().gap(2.0);
    for p in &s.keymap.problems {
        problems = problems.child(text(p.clone()).color(c(&k.danger_text)));
    }

    let panel = col()
        .key("settings")
        // While a shortcut is being recorded every key is the answer, Escape included; this
        // runs before the dialog's own Escape-to-close and before the focused control.
        .on_key_preview(|s: &mut App, ev: &KeyEvent, _: &mut Tx| s.record_key(ev))
        .role("dialog")
        .label("Settings")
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
        .child(crate::ui::drag_handle(
            row()
                .w_full()
                .h(48.0)
                .px(20.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
                .child(
                    text("Settings")
                        .font(type_::TITLE)
                        .color(c(&k.text_primary)),
                )
                .child(spacer())
                .child(small_chip(
                    k,
                    "settings-close".into(),
                    "Close",
                    false,
                    |s| s.close_settings(),
                )),
            "settings",
        ))
        .child({
            use crate::commands::SettingsSection as Sec;
            let nav_items = [
                (Sec::All, "all", "All"),
                (Sec::Appearance, "appearance", "Appearance"),
                (Sec::Files, "files", "Files & Layout"),
                (Sec::TabBar, "tabbar", "Tab Bar"),
                (Sec::Recents, "recents", "Recents"),
                (Sec::Watcher, "watcher", "File Watcher"),
                (Sec::Startup, "startup", "Startup"),
                (Sec::Web, "web", "Web Browser"),
                (Sec::Performance, "perf", "Performance"),
                (Sec::Plugins, "plugins", "Plugins"),
                (Sec::Shortcuts, "shortcuts", "Shortcuts"),
                (Sec::Updates, "updates", "Updates"),
            ];
            let mut nav = col()
                .key("settings-nav")
                .w(152.0)
                .h_full()
                .min_h(0.0)
                .px(10.0)
                .py(12.0)
                .gap(2.0)
                .border_sides([0.0, 1.0, 0.0, 0.0], c(&k.border_subtle))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                });
            for (sec, id, label) in nav_items {
                let selected = !searching && active_sec == sec;
                nav = nav.child(
                    row()
                        .key(format!("settings-sec-{id}"))
                        .role("button")
                        .label(label)
                        .w_full()
                        .h(30.0)
                        .px(10.0)
                        .radius(6.0)
                        .items_center()
                        .fill(if selected {
                            c(&k.row_selected_bg)
                        } else {
                            rune::color::Color::TRANSPARENT
                        })
                        .hover_fill(if selected {
                            c(&k.row_selected_bg)
                        } else {
                            c(&k.row_hover)
                        })
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut App| {
                            if let Some(st) = s.overlays.settings.as_mut() {
                                st.section = sec;
                                st.query = rune::TextEdit::new("");
                            }
                        })
                        .child(
                            text(label)
                                .font(type_::LABEL)
                                .color(if selected {
                                    c(&k.text_primary)
                                } else {
                                    c(&k.text_secondary)
                                })
                                .truncate(),
                        ),
                );
            }

            let mut content = col()
                .key("settings-scroll")
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .h_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(20.0)
                .py(16.0)
                .gap(16.0)
                .child(
                    // Not focused on open: a bare caret under the title looked like a stray bar.
                    row()
                        .w_full()
                        .h(32.0)
                        .px(10.0)
                        .radius(6.0)
                        .items_center()
                        .fill(c(&k.bg_recessed))
                        .border(1.0, c(&k.border_subtle))
                        .child(
                            crate::view::ink(text_input(&ui.query, type_::BODY), k)
                                .key("settings-search")
                                .label("Search settings")
                                .single_line()
                                .w_full()
                                .on_edit(|s: &mut App| {
                                    &mut s.overlays.settings.as_mut().expect("settings open").query
                                }),
                        ),
                );

            let mut any_shown = false;
            let section_cards = [
                (
                    Sec::Appearance,
                    in_sec(Sec::Appearance)
                        .then(|| settings_appearance_card(s, &q))
                        .flatten(),
                ),
                (
                    Sec::Files,
                    in_sec(Sec::Files)
                        .then(|| settings_files_card(s, &q))
                        .flatten(),
                ),
                (
                    Sec::TabBar,
                    in_sec(Sec::TabBar)
                        .then(|| settings_tabbar_card(s, &q))
                        .flatten(),
                ),
                (
                    Sec::Recents,
                    in_sec(Sec::Recents)
                        .then(|| settings_recents_card(s, &q))
                        .flatten(),
                ),
                (
                    Sec::Watcher,
                    in_sec(Sec::Watcher)
                        .then(|| settings_watcher_card(s, &q))
                        .flatten(),
                ),
                (
                    Sec::Startup,
                    in_sec(Sec::Startup)
                        .then(|| settings_startup_card(s, ui, &q))
                        .flatten(),
                ),
                (
                    Sec::Web,
                    in_sec(Sec::Web).then(|| settings_web_card(s, &q)).flatten(),
                ),
                (
                    Sec::Performance,
                    in_sec(Sec::Performance)
                        .then(|| settings_perf_card(s, &q))
                        .flatten(),
                ),
            ];
            for (_, maybe_body) in section_cards {
                if let Some(body) = maybe_body {
                    any_shown = true;
                    content = content.child(card(k, body));
                }
            }
            if in_sec(Sec::Plugins)
                && (!searching || settings_hit(&q, "Plugins install update extension"))
            {
                any_shown = true;
                content = content.child(plugins_section(s, &q));
            }
            if in_sec(Sec::Shortcuts)
                && let Some(body) = settings_shortcuts_card(s, ui, &q)
            {
                any_shown = true;
                content = content.child(card(k, body));
            }
            if in_sec(Sec::Updates)
                && let Some(body) = settings_updates_card(s, &q)
            {
                any_shown = true;
                content = content.child(card(k, body));
            }
            if !any_shown && searching {
                content = content.child(
                    text("No setting matches your search".to_string()).color(c(&k.text_secondary)),
                );
            }
            content = content.child(problems);

            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(nav)
                .child(content)
        });
    let panel = crate::glass::float(s, panel, 14.0, w);
    scrim(s, "settings-layer", window)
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
        .fill(crate::glass::fill(
            s,
            &k.bg_secondary,
            crate::glass::Surface::Chrome,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .child(text("Search").color(c(&k.text_secondary)))
        .child(
            crate::view::ink(text_input(&f.query, type_::BODY), k)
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
        .child(chip(k, "search-contents".into(), "In files", f.contents, {
            let on = f.contents;
            move |s| s.set_search_contents(!on)
        }))
        .child(text(status).color(c(&k.text_secondary)))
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
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.open_hit(i))
                .child(text(if h.is_dir { "▸" } else { " " }).color(c(&k.accent)))
                .child(text(name).color(c(&k.text_primary)))
                .child(text(place).color(c(&k.text_secondary)))
                .children(h.line.as_ref().map(|(n, l)| {
                    text(format!("{n}: {l}"))
                        .color(c(&k.text_secondary))
                        .truncate()
                })),
        );
    }
    col()
        .key("search-results")
        .w_full()
        .h((HIT_ROW * 8.0 + 8.0).min(HIT_ROW * f.hits.len().max(1) as f32 + 8.0))
        .fill(crate::glass::fill(
            s,
            &k.bg_elevated,
            crate::glass::Surface::Elevated,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .border(1.0, c(&k.border_subtle))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

fn plugins_section(s: &App, q: &str) -> El {
    let k = &s.theme.tokens;
    let mut sec = col()
        .w_full()
        .gap(6.0)
        .child(crate::ui::section_label(k, "Plugins"))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(chip(
                    k,
                    "plugins-folder".into(),
                    "Open plugins folder",
                    false,
                    |s| s.open_plugins_folder(),
                ))
                .child(chip(
                    k,
                    "plugins-check-updates".into(),
                    "Check for updates",
                    false,
                    |s| s.check_plugin_updates(),
                ))
                .child(
                    text("Plugins add commands and right-click menu items.")
                        .font(type_::LABEL)
                        .color(c(&k.text_muted)),
                ),
        )
        .children(s.overlays.settings.as_ref().map(|ui| {
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    row()
                        .grow(1.0)
                        .h(30.0)
                        .px(10.0)
                        .radius(6.0)
                        .items_center()
                        .fill(c(&k.bg_recessed))
                        .border(1.0, c(&k.border_subtle))
                        .child(
                            crate::view::ink(text_input(&ui.plugin_url, type_::BODY), k)
                                .key("plugin-github-url")
                                .label("GitHub repo (owner/repo) or .tmplugin URL")
                                .single_line()
                                .w_full()
                                .on_edit(|s: &mut App| {
                                    &mut s
                                        .overlays
                                        .settings
                                        .as_mut()
                                        .expect("settings open")
                                        .plugin_url
                                })
                                .on_submit(|s: &mut App, _| s.install_plugin_from_settings_url()),
                        ),
                )
                .child(chip(
                    k,
                    "plugin-github-install".into(),
                    "Install from GitHub",
                    false,
                    |s| s.install_plugin_from_settings_url(),
                ))
        }));
    let infos: Vec<_> = s
        .plugins
        .as_ref()
        .map(|h| h.info())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| q.is_empty() || fuzzy(q, &p.name).is_some() || fuzzy(q, &p.id).is_some())
        .collect();
    if !q.is_empty() && infos.is_empty() && fuzzy(q, "github install plugin").is_none() {
        return el();
    }
    if infos.is_empty() && s.plugin_problems.is_empty() {
        sec = sec.child(
            text(format!(
                "None installed. Put plugins in {}",
                s.plugins_dir().display()
            ))
            .color(c(&k.text_secondary)),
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
        let mut actions_row =
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .children(p.columns.iter().map(|col| {
                    let (cid, shown) = (col.id.clone(), s.settings.shown_columns.contains(&col.id));
                    chip(
                        k,
                        format!("plugin-column-{}", col.id),
                        &format!("Column: {}", col.title),
                        shown,
                        move |s| s.toggle_column(&cid),
                    )
                }));
        actions_row = actions_row
            .child(el().grow(1.0))
            .child({
                let sid = p.id.clone();
                chip(
                    k,
                    format!("plugin-share-{}", p.id),
                    "Share",
                    false,
                    move |s| s.share_plugin(&sid),
                )
            })
            .child({
                let uid = p.id.clone();
                chip(
                    k,
                    format!("plugin-remove-{}", p.id),
                    "Remove",
                    false,
                    move |s| s.uninstall_plugin(&uid),
                )
            });

        sec = sec.child(
            col()
                .key(format!("plugin-{}", p.id))
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(8.0)
                .radius(8.0)
                .fill(c(&k.bg_recessed))
                .border(1.0, c(&k.border_subtle))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    text(format!("{} {}", p.name, p.version))
                                        .color(c(&k.text_primary)),
                                )
                                .child(
                                    text(format!("{status} · {perms}"))
                                        .font(type_::LABEL)
                                        .color(c(&k.text_secondary)),
                                )
                                .child(
                                    text(format!("{} command(s)", p.commands))
                                        .font(type_::LABEL)
                                        .color(c(&k.text_muted)),
                                ),
                        )
                        .child(chip(
                            k,
                            format!("plugin-toggle-{}", p.id),
                            if on { "On" } else { "Off" },
                            on,
                            move |s| s.set_plugin_enabled(&id, !on),
                        )),
                )
                .child(actions_row),
        );
    }
    for e in &s.plugin_problems {
        sec = sec.child(text(e.clone()).color(c(&k.danger_text)));
    }
    sec
}

/// Lightweight, draggable floating HUD showing process CPU, GPU VRAM, and RAM usage.
pub fn perf_hud(s: &App, window: (f32, f32)) -> El {
    // On Windows the HUD is an owned native floating popup window so it stays above WebView2.
    #[cfg(windows)]
    {
        let _ = (s, window);
        el().key("perf-hud-native")
    }
    #[cfg(not(windows))]
    {
        if !s.settings.perf_overlay {
            return el().key("perf-hud-off");
        }
        let k = &s.theme.tokens;
        let label = s.perf_label();
        let w = (label.len() as f32 * 7.6 + 44.0).clamp(160.0, 380.0);
        let h = 30.0;
        let default_pos = [
            (window.0 - w - 14.0).max(8.0),
            (window.1 - h - 36.0).max(8.0),
        ];
        let [px, py] = s.perf_pos.unwrap_or(default_pos);
        let x = px.clamp(0.0, (window.0 - w).max(0.0));
        let y = py.clamp(0.0, (window.1 - h).max(0.0));
        let panel = row()
            .key("perf-hud")
            .absolute(x, y)
            .w(w)
            .h(h)
            .px(10.0)
            .gap(8.0)
            .radius(8.0)
            .items_center()
            .fill(crate::glass::fill(
                s,
                &k.bg_elevated,
                crate::glass::Surface::Elevated,
            ))
            .backdrop_blur(crate::glass::blur(s))
            .cursor(Cursor::Grab)
            .on_drag(
                move |s: &mut App, d: &mut rune::Drag, _: &mut Tx| match d.phase {
                    rune::Phase::Down => {
                        s.perf_drag_origin = s.perf_pos.unwrap_or(default_pos);
                    }
                    rune::Phase::Move | rune::Phase::Up => {
                        s.perf_pos =
                            Some([s.perf_drag_origin[0] + d.dx, s.perf_drag_origin[1] + d.dy]);
                    }
                },
            )
            .child(crate::ui::mono(label, c(&k.text_primary), 11.5))
            .child(spacer())
            .child(
                el().key("perf-hud-close")
                    .role("button")
                    .label("Hide performance HUD")
                    .size(16.0, 16.0)
                    .radius(4.0)
                    .center()
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut App| s.set_perf_overlay(false))
                    .child(text("×").color(c(&k.text_muted))),
            );
        crate::glass::float(s, panel, 8.0, w)
    }
}

/// Dedicated full-area pane for the Disk & Space Analyzer: stacked proportional bar,
/// drill-down, rescan, expandable folder tree, and Trash actions.
pub fn disk_analyzer_pane(s: &App, tab_id: u64) -> El {
    let Some(da) = s.disk_analyzer_by_id(tab_id) else {
        return el().key("disk-analyzer-off");
    };
    let k = &s.theme.tokens;
    let focused_path = da
        .graph
        .as_ref()
        .map(|g| g.node(da.focused).path.clone())
        .unwrap_or_else(|| da.root.clone());
    let has_up = da
        .graph
        .as_ref()
        .and_then(|g| g.node(da.focused).parent)
        .is_some()
        || da.root.parent().is_some();
    let open_path = focused_path.clone();

    let bar_palette = [
        rune::Color::p3(0.31, 0.55, 1.00),
        rune::Color::p3(0.20, 0.78, 0.54),
        rune::Color::p3(0.96, 0.65, 0.14),
        rune::Color::p3(0.91, 0.39, 0.32),
        rune::Color::p3(0.61, 0.45, 1.00),
        rune::Color::p3(0.18, 0.77, 0.71),
        rune::Color::p3(1.00, 0.49, 0.71),
        rune::Color::p3(0.55, 0.60, 0.68),
    ];

    let mut header = row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Disk & Space Analyzer")
                        .font(type_::TITLE)
                        .color(c(&k.text_primary)),
                )
                .child(
                    text(focused_path.display().to_string())
                        .font(type_::LABEL)
                        .color(c(&k.text_muted)),
                ),
        );
    if has_up {
        header = header.child(
            el().key("da-up")
                .role("button")
                .label("Parent folder")
                .px(10.0)
                .py(5.0)
                .radius(6.0)
                .border(1.0, c(&k.border_subtle))
                .hover_fill(c(&k.row_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.focus_disk_parent(tab_id))
                .child(text("↑ Up").font(type_::LABEL).color(c(&k.text_primary))),
        );
    }
    header = header
        .child(
            el().key("da-rescan")
                .role("button")
                .label("Rescan folder")
                .px(10.0)
                .py(5.0)
                .radius(6.0)
                .border(1.0, c(&k.border_subtle))
                .hover_fill(c(&k.row_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.rescan_disk_analyzer(tab_id))
                .child(text("Rescan").font(type_::LABEL).color(c(&k.text_primary))),
        )
        .child(
            el().key("da-open")
                .role("button")
                .label("Open folder in Trailmix")
                .px(10.0)
                .py(5.0)
                .radius(6.0)
                .fill(c(&k.accent))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| {
                    s.close_disk_analyzer(tab_id);
                    s.dispatch(trailmix_explorer::Command::Navigate(open_path.clone()));
                })
                .child(text("Open").font(type_::LABEL).color(c(&k.accent_text))),
        )
        .child(
            el().key("da-close")
                .role("button")
                .label("Close disk analyzer")
                .size(28.0, 28.0)
                .radius(6.0)
                .center()
                .hover_fill(c(&k.row_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.close_disk_analyzer(tab_id))
                .child(text("×").color(c(&k.text_secondary))),
        );

    let mut content = col().grow(1.0).min_h(0.0).w_full();
    if da.scanning {
        let p = &da.progress;
        let stats = format!(
            "{} · {} files · {} folders",
            trailmix_core::fmt::human_size(p.bytes),
            p.files,
            p.dirs
        );
        content = content.child(
            col()
                .grow(1.0)
                .w_full()
                .px(24.0)
                .gap(8.0)
                .center()
                .child(
                    text("Scanning all entries…")
                        .font(type_::TITLE)
                        .color(c(&k.text_primary)),
                )
                .child(crate::ui::mono(stats, c(&k.text_secondary), 12.0))
                .child(
                    text(p.current_path.clone())
                        .font(type_::LABEL)
                        .color(c(&k.text_muted)),
                ),
        );
    } else if let Some(graph) = &da.graph {
        let focused = graph.node(da.focused);
        let total = focused.size.max(1);
        let summary_text = format!(
            "{} total · {} files · {} folders · {} graph nodes",
            trailmix_core::fmt::human_size(focused.size),
            focused.files,
            focused.dirs,
            graph.total_nodes()
        );

        let mut bar = row().w_full().h(14.0).radius(6.0).fill(c(&k.row_hover));
        let mut bar_sum = 0u64;
        for (idx, &child_id) in focused.children.iter().take(8).enumerate() {
            let child = graph.node(child_id);
            if child.size == 0 {
                continue;
            }
            bar_sum = bar_sum.saturating_add(child.size);
            let frac = (child.size as f32 / total as f32).max(0.005);
            let mut seg = el()
                .key(format!("da-bar-{idx}"))
                .grow(frac)
                .h_full()
                .fill(bar_palette[idx % bar_palette.len()]);
            if child.is_dir {
                seg = seg
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| s.focus_disk_node(tab_id, child_id));
            }
            bar = bar.child(seg);
        }
        if focused.size > bar_sum {
            let rem = ((focused.size - bar_sum) as f32 / total as f32).max(0.005);
            bar = bar.child(el().grow(rem).h_full().fill(c(&k.border_subtle)));
        }

        let ancestors = graph.ancestors(focused.id);
        let mut crumbs = row().w_full().gap(4.0).items_center();
        for (idx, &anc_id) in ancestors.iter().enumerate() {
            let anc = graph.node(anc_id);
            if idx > 0 {
                crumbs = crumbs.child(text("›").font(type_::LABEL).color(c(&k.text_muted)));
            }
            let is_last = idx + 1 == ancestors.len();
            crumbs = crumbs.child(
                el().key(format!("da-crumb-{idx}"))
                    .role("button")
                    .px(6.0)
                    .py(2.0)
                    .radius(4.0)
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| s.focus_disk_node(tab_id, anc_id))
                    .child(text(anc.name.clone()).font(type_::LABEL).color(if is_last {
                        c(&k.text_primary)
                    } else {
                        c(&k.text_secondary)
                    })),
            );
        }

        content = content.child(
            col()
                .w_full()
                .px(16.0)
                .py(10.0)
                .gap(8.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
                .child(crumbs)
                .child(
                    text(summary_text)
                        .font(type_::LABEL)
                        .color(c(&k.text_secondary)),
                )
                .child(bar),
        );

        let mut rows: Vec<(usize, crate::diskanalyzer::NodeId)> = Vec::new();
        fn flatten(
            graph: &crate::diskanalyzer::DiskGraph,
            node_id: crate::diskanalyzer::NodeId,
            depth: usize,
            expanded: &std::collections::HashSet<crate::diskanalyzer::NodeId>,
            out: &mut Vec<(usize, crate::diskanalyzer::NodeId)>,
        ) {
            out.push((depth, node_id));
            let node = graph.node(node_id);
            if node.is_dir && expanded.contains(&node_id) {
                for &ch_id in &node.children {
                    flatten(graph, ch_id, depth + 1, expanded, out);
                }
            }
        }
        flatten(graph, focused.id, 0, &da.expanded, &mut rows);

        let row_count = rows.len();
        let rows_rc = std::rc::Rc::new(rows);
        let ver = (tab_id as usize)
            .wrapping_mul(31)
            .wrapping_add(da.scan_id as usize)
            .wrapping_mul(31)
            .wrapping_add(row_count)
            .wrapping_mul(31)
            .wrapping_add(da.focused)
            .wrapping_mul(31)
            .wrapping_add(da.expanded.len());

        let list = col()
            .key("da-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .py(4.0)
            .px(8.0)
            .child(
                col()
                    .key("da-rows")
                    .w_full()
                    .growth(rune::GrowthSpec::default())
                    .virtual_rows(
                        row_count,
                        30.0,
                        move |_s: &App, idx| std::borrow::Cow::Owned(format!("da-row-{idx}")),
                        move |s: &App, idx| {
                            let Some(&(depth, node_id)) = rows_rc.get(idx) else {
                                return el().h(30.0);
                            };
                            let Some(da) = s.disk_analyzer_by_id(tab_id) else {
                                return el().h(30.0);
                            };
                            let Some(graph) = &da.graph else {
                                return el().h(30.0);
                            };
                            if node_id >= graph.nodes.len() {
                                return el().h(30.0);
                            }
                            let k = &s.theme.tokens;
                            let node = graph.node(node_id);
                            let is_dir = node.is_dir;
                            let is_exp = da.expanded.contains(&node_id);
                            let frac = (node.size as f32 / total as f32).clamp(0.0, 1.0);
                            let pct = (node.size as f64 * 100.0) / total as f64;
                            let p_open = node.path.clone();
                            let bar_col = bar_palette[idx % bar_palette.len()];
                            let chevron = if is_dir {
                                el().key(format!("da-tog-{idx}"))
                                    .role("button")
                                    .label(if is_exp { "Collapse" } else { "Expand" })
                                    .size(18.0, 18.0)
                                    .center()
                                    .radius(4.0)
                                    .hover_fill(c(&k.row_hover))
                                    .cursor(Cursor::Pointer)
                                    .on_press(move |s: &mut App| {
                                        s.toggle_disk_node(tab_id, node_id)
                                    })
                                    .child(
                                        text(if is_exp { "▾" } else { "▸" })
                                            .color(c(&k.text_secondary)),
                                    )
                            } else {
                                el().size(18.0, 18.0)
                                    .center()
                                    .child(text("·").color(c(&k.text_muted)))
                            };
                            let name_el = if is_dir {
                                el().grow(1.0)
                                    .min_w(0.0)
                                    .cursor(Cursor::Pointer)
                                    .on_press(move |s: &mut App| s.focus_disk_node(tab_id, node_id))
                                    .child(
                                        text(node.name.clone())
                                            .color(c(&k.text_primary))
                                            .truncate(),
                                    )
                            } else {
                                el().grow(1.0).min_w(0.0).child(
                                    text(node.name.clone())
                                        .color(c(&k.text_secondary))
                                        .truncate(),
                                )
                            };
                            let mut r = row()
                                .key(format!("da-row-{idx}"))
                                .w_full()
                                .h(28.0)
                                .pl(8.0 + (depth as f32) * 18.0)
                                .pr(8.0)
                                .gap(8.0)
                                .radius(5.0)
                                .items_center()
                                .hover_fill(c(&k.row_hover))
                                .child(chevron)
                                .child(name_el)
                                .child(
                                    row()
                                        .w(110.0)
                                        .h(6.0)
                                        .radius(3.0)
                                        .fill(c(&k.row_hover))
                                        .child(el().grow(frac.max(0.001)).h_full().fill(bar_col))
                                        .child(el().grow((1.0 - frac).max(0.001)).h_full()),
                                )
                                .child(el().w(52.0).justify_end().child(crate::ui::mono(
                                    format!("{pct:.1}%"),
                                    c(&k.text_muted),
                                    11.0,
                                )))
                                .child(el().w(78.0).justify_end().child(crate::ui::mono(
                                    trailmix_core::fmt::human_size(node.size),
                                    c(&k.text_primary),
                                    11.0,
                                )));
                            if is_dir {
                                r = r.child(
                                    el().key(format!("da-go-{idx}"))
                                        .role("button")
                                        .label("Open folder")
                                        .px(6.0)
                                        .py(2.0)
                                        .radius(4.0)
                                        .hover_fill(c(&k.border_subtle))
                                        .cursor(Cursor::Pointer)
                                        .on_press(move |s: &mut App| {
                                            s.show_pane(crate::app::ActivePane::Files);
                                            s.dispatch(trailmix_explorer::Command::Navigate(
                                                p_open.clone(),
                                            ));
                                        })
                                        .child(
                                            text("↗").font(type_::LABEL).color(c(&k.text_muted)),
                                        ),
                                );
                            } else {
                                r = r.child(el().w(24.0));
                            }
                            if node_id != graph.root {
                                r = r.child(
                                    el().key(format!("da-del-{idx}"))
                                        .role("button")
                                        .label("Move to Trash")
                                        .size(24.0, 22.0)
                                        .radius(4.0)
                                        .center()
                                        .hover_fill(c(&k.danger_hover_bg))
                                        .cursor(Cursor::Pointer)
                                        .on_press(move |s: &mut App| {
                                            s.delete_disk_node(tab_id, node_id)
                                        })
                                        .child(crate::icons::trash_icon(c(&k.danger_text))),
                                );
                            } else {
                                r = r.child(el().w(24.0));
                            }
                            el().w_full().h(30.0).py(1.0).child(r)
                        },
                    )
                    .virtual_rows_version(ver),
            );
        content = content.child(list);
    }

    col()
        .key("disk-analyzer-pane")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .fill(c(&k.bg_primary))
        .child(header)
        .child(content)
}

/// Declarative UI pane rendered natively inside the main window (`Action::OpenUi`).
pub fn plugin_ui_pane(s: &App) -> El {
    if !s.plugin_ui.open {
        return el().key("plugin-ui-off");
    }
    let k = &s.theme.tokens;
    let plugin_id = s.plugin_ui.plugin_id.clone();

    let mut title_col = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(s.plugin_ui.title.clone())
            .font(type_::TITLE)
            .color(c(&k.text_primary)),
    );
    if let Some(sub) = &s.plugin_ui.subtitle {
        title_col = title_col.child(text(sub.clone()).font(type_::LABEL).color(c(&k.text_muted)));
    }

    let header = row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
        .child(title_col)
        .child(
            el().key("pui-close")
                .role("button")
                .label("Close plugin panel")
                .size(28.0, 28.0)
                .radius(6.0)
                .center()
                .hover_fill(c(&k.row_hover))
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut App| s.close_plugin_ui())
                .child(text("×").color(c(&k.text_secondary))),
        );

    let mut body = col()
        .key("plugin-ui-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(16.0)
        .py(12.0)
        .gap(8.0);
    let mut seq = 0usize;
    for node in &s.plugin_ui.body {
        body = body.child(render_plugin_node(node, &plugin_id, k, &mut seq));
    }

    col()
        .key("plugin-ui-pane")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .fill(c(&k.bg_primary))
        .child(header)
        .child(body)
}

fn render_plugin_node(
    node: &trailmix_plugin::UiNode,
    plugin_id: &str,
    k: &trailmix_theme::Tokens,
    seq: &mut usize,
) -> El {
    use trailmix_plugin::UiNode;
    let id = *seq;
    *seq += 1;
    let palette = [
        rune::Color::p3(0.31, 0.55, 1.00),
        rune::Color::p3(0.20, 0.78, 0.54),
        rune::Color::p3(0.96, 0.65, 0.14),
        rune::Color::p3(0.91, 0.39, 0.32),
        rune::Color::p3(0.61, 0.45, 1.00),
        rune::Color::p3(0.18, 0.77, 0.71),
    ];
    match node {
        UiNode::Text {
            text: label,
            muted,
            mono,
        } => {
            let col_c = if *muted {
                c(&k.text_muted)
            } else {
                c(&k.text_primary)
            };
            if *mono {
                crate::ui::mono(label.clone(), col_c, 11.5)
            } else {
                text(label.clone()).color(col_c)
            }
        }
        UiNode::Row { gap, children } => {
            let mut r = row()
                .key(format!("pui-r-{id}"))
                .w_full()
                .gap((*gap).min(32) as f32)
                .items_center();
            for ch in children {
                r = r.child(render_plugin_node(ch, plugin_id, k, seq));
            }
            r
        }
        UiNode::Col { gap, children } => {
            let mut cl = col()
                .key(format!("pui-c-{id}"))
                .w_full()
                .gap((*gap).min(32) as f32);
            for ch in children {
                cl = cl.child(render_plugin_node(ch, plugin_id, k, seq));
            }
            cl
        }
        UiNode::Button {
            label,
            action,
            primary,
            danger,
        } => {
            let pid = plugin_id.to_string();
            let act = action.clone();
            let mut btn = el()
                .key(format!("pui-b-{id}"))
                .role("button")
                .px(10.0)
                .py(5.0)
                .radius(6.0)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.invoke_plugin_ui_action(pid.clone(), act.clone()));
            let txt_col = if *primary {
                btn = btn.fill(c(&k.accent));
                c(&k.accent_text)
            } else if *danger {
                btn = btn
                    .border(1.0, c(&k.border_subtle))
                    .hover_fill(c(&k.row_hover));
                rune::Color::p3(0.91, 0.39, 0.32)
            } else {
                btn = btn
                    .border(1.0, c(&k.border_subtle))
                    .hover_fill(c(&k.row_hover));
                c(&k.text_primary)
            };
            btn.child(text(label.clone()).font(type_::LABEL).color(txt_col))
        }
        UiNode::Bar {
            permille,
            color_index,
        } => {
            let frac = (f32::from((*permille).min(1000)) / 1000.0).clamp(0.0, 1.0);
            let fill = palette[usize::from(*color_index) % palette.len()];
            row()
                .key(format!("pui-bar-{id}"))
                .grow(1.0)
                .h(8.0)
                .radius(4.0)
                .fill(c(&k.row_hover))
                .child(el().grow(frac.max(0.001)).h_full().fill(fill))
                .child(el().grow((1.0 - frac).max(0.001)).h_full())
        }
        UiNode::Divider => el()
            .key(format!("pui-div-{id}"))
            .w_full()
            .h(1.0)
            .fill(c(&k.border_subtle)),
    }
}
