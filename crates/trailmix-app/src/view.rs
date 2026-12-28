//! Views: pure functions of `App`. No file logic lives here.

use crate::app::App;
use crate::glass::Surface;
use rune::color::{self, Color};
use rune::tok::type_;
use rune::{
    Cursor, Cx, El, GrowthSpec, Key, KeyEvent, PointerPress, ScrollSpec, Tx, col, el, row, spacer,
    text, text_input,
};
use std::borrow::Cow;
use std::path::PathBuf;
use trailmix_core::fmt::{format_time, human_size};
use trailmix_core::ops::Resolution;
use trailmix_core::{EntryKind, SortKey};
use trailmix_explorer::menu::{MenuAction, MenuItem, Target};
use trailmix_explorer::{Command, Select};
use trailmix_theme::{Hex, Tokens};

pub(crate) const ROW_H: f32 = 32.0;
const SIZE_W: f32 = 96.0;
const DATE_W: f32 = 168.0;
/// Gap between the right-aligned Size text and the Modified column.
const SIZE_GAP: f32 = 20.0;

/// Text-field colours from the theme: without them a field keeps the toolkit's own (light text
/// in a dark scheme), which disappears on a light theme.
pub(crate) fn ink(field: El, k: &Tokens) -> El {
    field
        .color(c(&k.text_primary))
        .caret_color(c(&k.accent))
        .selection_color(c(&k.row_selected_bg))
}

pub(crate) fn c(h: &Hex) -> Color {
    color::hex(&h.0).unwrap_or(Color::TRANSPARENT)
}

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = &s.theme.tokens;
    static FIRST_VIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !FIRST_VIEW.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::trace_startup("first_view");
    }
    let window = cx.window_size();
    // Windows' caption buttons follow the theme, not the system's light/dark setting.
    cx.caption_color(c(&k.text_primary));
    let insets = cx.chrome_insets();
    s.win_size.set([window.0, window.1]);
    s.ui_scale.set(cx.env().scale.max(1.0));
    match s.settings.animation_speed {
        v if v <= 0.0 => cx.reduced_motion(true),
        v => cx.time_scale(v.clamp(0.25, 10.0)),
    }
    let pos = s.settings.tab_bar_position.as_str();
    let show_tb = tab_bar_shown(s);
    let tb_w = if show_tb && matches!(pos, "left" | "right") {
        tab_bar_width(&s.settings.tab_bar_size)
    } else {
        0.0
    };
    let top_drag = !(show_tb && pos == "top");
    let drag_h = if top_drag
        && !matches!(
            s.active_pane,
            crate::app::ActivePane::Files | crate::app::ActivePane::Web
        ) {
        34.0
    } else {
        0.0
    };
    if s.active_pane == crate::app::ActivePane::Web {
        s.webview_bounds.set(webview_bounds_for(
            window,
            &s.settings.tab_bar_position,
            show_tb,
            &s.settings.tab_bar_size,
        ));
    }

    let mut content_col = col().grow(1.0).min_w(0.0).min_h(0.0);
    if drag_h > 0.0 {
        content_col = content_col.child(top_drag_strip(s, insets));
    }
    match s.active_pane {
        crate::app::ActivePane::Files => {
            let mut tb = toolbar(s);
            if top_drag {
                tb = tb
                    .pl(8.0
                        + if pos == "left" && show_tb {
                            0.0
                        } else {
                            insets.leading
                        })
                    .pr(8.0
                        + if pos == "right" && show_tb {
                            0.0
                        } else {
                            insets.trailing
                        })
                    .window_drag();
            }
            content_col = content_col
                .child(tb)
                .child(crate::overlays::search_bar(s))
                .child(crate::overlays::search_results(s))
                .child(conflict_banner(s))
                .child(
                    row()
                        .key("main")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .child(crate::sidebar::sidebar(s))
                        .child(
                            col()
                                .key("lists")
                                .fill(crate::glass::fill(s, &k.bg_primary, Surface::Content))
                                .grow(1.0)
                                .min_w(0.0)
                                .min_h(0.0)
                                .child(unsplit_header(s))
                                .child(panes(
                                    s,
                                    window.0 - tb_w - s.preview_extent() - s.sidebar_extent(),
                                )),
                        )
                        .child(crate::preview::pane(s, cx)),
                );
        }
        crate::app::ActivePane::Web => {
            let mut wb = webview_bar(s);
            if top_drag {
                wb = wb
                    .pl(8.0
                        + if pos == "left" && show_tb {
                            0.0
                        } else {
                            insets.leading
                        })
                    .pr(8.0
                        + if pos == "right" && show_tb {
                            0.0
                        } else {
                            insets.trailing
                        })
                    .window_drag();
            }
            content_col = content_col
                .child(wb)
                .child(el().key("webview-space").w_full().grow(1.0).min_h(0.0));
        }
        crate::app::ActivePane::DiskAnalyzer(tab_id) => {
            content_col = content_col.child(crate::overlays::disk_analyzer_pane(s, tab_id));
        }
        crate::app::ActivePane::PluginUi => {
            content_col = content_col.child(crate::overlays::plugin_ui_pane(s));
        }
    }
    content_col = content_col.child(job_panel(s)).child(status_bar(s));

    let shell: El = match (show_tb, pos) {
        (true, "bottom") => col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(content_col)
            .child(tab_bar(s, insets, true)),
        (true, "left") => row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(tab_bar_vertical(s, insets, tb_w, false))
            .child(content_col),
        (true, "right") => row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(content_col)
            .child(tab_bar_vertical(s, insets, tb_w, true)),
        (true, _) => col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(tab_bar(s, insets, false))
            .child(content_col),
        (false, _) => content_col,
    };

    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill({
            s.seen_backdrop.set(cx.window_backdrop());
            crate::glass::root_fill(s, cx.window_backdrop())
        })
        .children(crate::glass::wash(s, window, cx.window_backdrop()))
        .child(shell)
        .child(context_menu(s, window))
        .child(crate::overlays::palette(s, window))
        .child(crate::overlays::settings(s, window))
        .child(crate::bulk::dialog(s, window))
        .child(crate::themeedit::dialog(s, window))
        .child(tab_ghost(s))
        .child(crate::preview::quick_look(s, cx, window))
        .child(properties_panel(s, window))
        .child(crate::dupes::dialog(s, window))
        .child(crate::plugininstall::dialog(s, window))
        .child(crate::whatsnew::dialog(s, window))
        .child(crate::overlays::perf_hud(s, window))
}

fn button(k: &Tokens, key: &str, label: &str, enabled: bool, f: impl Fn(&mut App) + 'static) -> El {
    let b = el()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .size(30.0, 28.0)
        .radius(6.0)
        .center()
        .child(text(label.to_string()).color(if enabled {
            c(&k.text_primary)
        } else {
            c(&k.text_secondary).alpha(0.5)
        }));
    if enabled {
        b.focusable(true).cursor(Cursor::Pointer).on_press(f)
    } else {
        b.hit().cursor(Cursor::NotAllowed)
    }
}

/// Height of the tab bar, which is also the window's title bar (the system's caption buttons or
/// traffic lights sit in it).
pub const TAB_H: f32 = 40.0;

pub(crate) fn tab_bar_height(size: &str) -> f32 {
    match size {
        "compact" => 30.0,
        "large" => 48.0,
        _ => TAB_H,
    }
}

pub(crate) fn tab_bar_width(size: &str) -> f32 {
    match size {
        "compact" => 148.0,
        "large" => 224.0,
        _ => 184.0,
    }
}

pub(crate) fn tab_bar_shown(s: &App) -> bool {
    match s.settings.tab_bar_visibility.as_str() {
        "hidden" => false,
        "multiple" => {
            s.explorer.tabs().len() > 1
                || s.has_web_plugin()
                || !s.disk_analyzers.is_empty()
                || s.plugin_ui.open
                || s.active_pane != crate::app::ActivePane::Files
        }
        _ => true,
    }
}

pub(crate) fn webview_bounds_for(
    window: (f32, f32),
    pos: &str,
    show_tb: bool,
    size: &str,
) -> trailmix_webview::Bounds {
    let tb_h = if show_tb && matches!(pos, "top" | "bottom") {
        tab_bar_height(size)
    } else {
        0.0
    };
    let tb_w = if show_tb && matches!(pos, "left" | "right") {
        tab_bar_width(size)
    } else {
        0.0
    };
    let x = if show_tb && pos == "left" { tb_w } else { 0.0 };
    let y = if show_tb && pos == "top" { tb_h } else { 0.0 } + 38.0; // webview_bar
    let width = (window.0 - tb_w).max(0.0);
    let height = (window.1 - tb_h - 38.0 - 26.0).max(0.0); // webview_bar + status_bar
    trailmix_webview::Bounds {
        x: x as i32,
        y: y as i32,
        width: width as u32,
        height: height as u32,
    }
}

fn top_drag_strip(s: &App, insets: rune::ChromeInsets) -> El {
    let k = &s.theme.tokens;
    row()
        .key("top-drag-strip")
        .w_full()
        .h(34.0)
        .pl(8.0 + insets.leading)
        .pr(8.0 + insets.trailing)
        .gap(6.0)
        .items_center()
        .window_drag()
        .fill(crate::glass::fill(s, &k.bg_window, Surface::Chrome))
        .child(spacer())
        .child(pane_chips(s, false))
        .child(button(k, "theme", "◐", true, |s| s.toggle_theme()))
        .child(button(k, "settings-open", "⚙", true, |s| {
            s.open_settings()
        }))
}

/// Switcher controls shown on the right side of the tab bar (and back-to-Files when bar is hidden).
fn pane_chips(s: &App, vertical: bool) -> El {
    let k = &s.theme.tokens;
    let mut wrap = if vertical {
        col().w_full().gap(4.0)
    } else {
        row().gap(4.0).items_center()
    };
    if !tab_bar_shown(s) && s.active_pane != crate::app::ActivePane::Files {
        wrap = wrap.child(crate::overlays::chip(
            k,
            "pane-files".into(),
            "Files",
            false,
            |s| s.show_pane(crate::app::ActivePane::Files),
        ));
    }
    if s.has_web_plugin() {
        wrap = wrap.child(crate::overlays::chip(
            k,
            "webview-toggle".into(),
            "Web",
            s.active_pane == crate::app::ActivePane::Web,
            |s| s.toggle_webview(),
        ));
    }
    wrap
}

fn tab_bar_vertical(s: &App, insets: rune::ChromeInsets, width: f32, right: bool) -> El {
    let k = &s.theme.tokens;
    let ex = &s.explorer;
    let row_h = (tab_bar_height(&s.settings.tab_bar_size) - 6.0).max(24.0);
    let mut tabs = col()
        .key("tab-strip")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(2.0);
    if s.active_pane == crate::app::ActivePane::Web {
        for (i, tab) in s.web_tabs.iter().enumerate() {
            let active = i == s.web_active;
            tabs = tabs.child(
                row()
                    .key(format!("web-tab-{}", tab.id))
                    .w_full()
                    .h(row_h)
                    .px(8.0)
                    .gap(6.0)
                    .radius(6.0)
                    .items_center()
                    .fill(if active {
                        c(&k.bg_secondary)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| s.activate_web_tab(i))
                    .child(
                        text(tab.title.clone())
                            .color(c(&k.text_primary))
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        el().key(format!("web-tab-close-{}", tab.id))
                            .role("button")
                            .label("Close tab")
                            .size(16.0, 16.0)
                            .radius(4.0)
                            .center()
                            .hover_fill(c(&k.row_hover))
                            .on_press(move |s: &mut App| s.close_web_tab(i))
                            .child(text("×").color(c(&k.text_muted))),
                    ),
            );
        }
        tabs = tabs.child(button(k, "web-new-tab", "+", true, |s| {
            s.open_web_tab("https://duckduckgo.com");
        }));
    } else {
        for (i, t) in ex.tabs().iter().enumerate() {
            let active = i == ex.active_index() && s.active_pane == crate::app::ActivePane::Files;
            if ex.partner_index() == Some(i) {
                continue;
            }
            let title = if ex.is_pinned(t.id) {
                format!("◆ {}", pane_title(t))
            } else {
                pane_title(t)
            };
            let id = t.id;
            tabs = tabs.child(
                el().key(format!("tab-{}", id.0))
                    .role("tab")
                    .label(title.clone())
                    .w_full()
                    .h(row_h)
                    .px(10.0)
                    .radius(6.0)
                    .items_center()
                    .fill(if active {
                        c(&k.bg_secondary)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| {
                        s.show_pane(crate::app::ActivePane::Files);
                        s.activate_tab(id);
                    })
                    .child(
                        text(title)
                            .color(if active {
                                c(&k.text_primary)
                            } else {
                                c(&k.text_secondary)
                            })
                            .truncate(),
                    ),
            );
        }
        for da in &s.disk_analyzers {
            let tab_id = da.id;
            let active = s.active_pane == crate::app::ActivePane::DiskAnalyzer(tab_id);
            let folder = da
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| da.root.display().to_string());
            let title = format!("DA: {folder}");
            tabs = tabs.child(
                row()
                    .key(format!("pane-disk-analyzer-{tab_id}"))
                    .role("tab")
                    .label(title.clone())
                    .w_full()
                    .h(row_h)
                    .px(10.0)
                    .gap(6.0)
                    .radius(6.0)
                    .items_center()
                    .fill(if active {
                        c(&k.bg_secondary)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| {
                        s.show_pane(crate::app::ActivePane::DiskAnalyzer(tab_id));
                    })
                    .child(
                        text(title)
                            .color(if active {
                                c(&k.text_primary)
                            } else {
                                c(&k.text_secondary)
                            })
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        el().key(format!("pane-disk-analyzer-close-{tab_id}"))
                            .role("button")
                            .label("Close Disk Analyzer")
                            .size(16.0, 16.0)
                            .radius(4.0)
                            .center()
                            .hover_fill(c(&k.row_hover))
                            .on_press(move |s: &mut App| s.close_disk_analyzer(tab_id))
                            .child(text("×").color(c(&k.text_muted))),
                    ),
            );
        }
        if s.plugin_ui.open {
            let active = s.active_pane == crate::app::ActivePane::PluginUi;
            let title = if s.plugin_ui.title.is_empty() {
                "Plugin".to_string()
            } else {
                s.plugin_ui.title.clone()
            };
            tabs = tabs.child(
                row()
                    .key("pane-plugin-ui")
                    .role("tab")
                    .label(title.clone())
                    .w_full()
                    .h(row_h)
                    .px(10.0)
                    .gap(6.0)
                    .radius(6.0)
                    .items_center()
                    .fill(if active {
                        c(&k.bg_secondary)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover_fill(c(&k.row_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut App| s.show_pane(crate::app::ActivePane::PluginUi))
                    .child(
                        text(title)
                            .color(if active {
                                c(&k.text_primary)
                            } else {
                                c(&k.text_secondary)
                            })
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        el().key("pane-plugin-ui-close")
                            .role("button")
                            .label("Close plugin pane")
                            .size(16.0, 16.0)
                            .radius(4.0)
                            .center()
                            .hover_fill(c(&k.row_hover))
                            .on_press(|s: &mut App| s.close_plugin_ui())
                            .child(text("×").color(c(&k.text_muted))),
                    ),
            );
        }
        tabs = tabs.child(button(k, "new-tab", "+", true, |s| {
            s.show_pane(crate::app::ActivePane::Files);
            s.dispatch(Command::NewTab);
        }));
    }
    let _ = insets;
    col()
        .key("tab-bar-vertical")
        .w(width)
        .h_full()
        .min_h(0.0)
        .px(6.0)
        .py(8.0)
        .gap(8.0)
        .fill(crate::glass::fill(s, &k.bg_window, Surface::Chrome))
        .backdrop_blur(crate::glass::blur(s))
        .border_sides(
            if right {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 1.0, 0.0, 0.0]
            },
            c(&k.border_subtle),
        )
        .child(tabs)
        .child(pane_chips(s, true))
        .child(
            row()
                .w_full()
                .gap(4.0)
                .items_center()
                .child(button(k, "theme", "◐", true, |s| s.toggle_theme()))
                .child(button(k, "settings-open", "⚙", true, |s| {
                    s.open_settings()
                })),
        )
}

fn tab_bar(s: &App, insets: rune::ChromeInsets, bottom: bool) -> El {
    let k = &s.theme.tokens;
    let ex = &s.explorer;
    let h = tab_bar_height(&s.settings.tab_bar_size);
    let mut bar = row()
        .w_full()
        .h(h)
        .pl(8.0 + if bottom { 0.0 } else { insets.leading })
        .pr(8.0 + if bottom { 0.0 } else { insets.trailing })
        .gap(4.0)
        .fill(crate::glass::fill(s, &k.bg_window, Surface::Chrome))
        .backdrop_blur(crate::glass::blur(s))
        .items_end();
    if !bottom {
        // Empty parts of the top bar move the window; the tabs and buttons keep their presses.
        bar = bar.window_drag();
    }
    let mid = |e: El| row().h(h).items_center().child(e);
    if s.active_pane == crate::app::ActivePane::Web {
        let mut strip = row()
            .key("web-tab-strip")
            .min_w(0.0)
            .shrink_by(1.0)
            .h_full()
            .gap(2.0)
            .items_end();
        for (i, tab) in s.web_tabs.iter().enumerate() {
            let active = i == s.web_active;
            let sleeping = tab.host.is_none();
            let label = if sleeping {
                format!("💤 {}", tab.title)
            } else {
                tab.title.clone()
            };
            strip = strip.child(
                row()
                    .key(format!("web-tab-{}", tab.id))
                    .h(30.0)
                    .px(10.0)
                    .gap(6.0)
                    .corners([7.0, 7.0, 0.0, 0.0])
                    .items_center()
                    .fill(if active {
                        crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover_fill(if active {
                        crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                    } else {
                        c(&k.row_hover)
                    })
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut App| s.activate_web_tab(i))
                    .child(
                        text(label)
                            .color(if sleeping {
                                c(&k.text_muted)
                            } else if active {
                                c(&k.text_primary)
                            } else {
                                c(&k.text_secondary)
                            })
                            .truncate(),
                    )
                    .children((!sleeping).then(|| {
                        el().key(format!("web-tab-sleep-{}", tab.id))
                            .role("button")
                            .label("Hibernate tab")
                            .size(16.0, 16.0)
                            .radius(4.0)
                            .center()
                            .hover_fill(c(&k.row_hover))
                            .cursor(Cursor::Pointer)
                            .on_press(move |s: &mut App| {
                                s.hibernate_web_tab(i);
                                if i == s.web_active {
                                    s.show_pane(crate::app::ActivePane::Files);
                                }
                            })
                            .child(text("💤").color(c(&k.text_muted)))
                    }))
                    .child(
                        el().key(format!("web-tab-close-{}", tab.id))
                            .role("button")
                            .label("Close tab")
                            .size(16.0, 16.0)
                            .radius(4.0)
                            .center()
                            .hover_fill(c(&k.row_hover))
                            .cursor(Cursor::Pointer)
                            .on_press(move |s: &mut App| s.close_web_tab(i))
                            .child(text("×").color(c(&k.text_muted))),
                    ),
            );
        }
        strip = strip.child(mid(button(k, "web-new-tab", "+", true, |s| {
            s.open_web_tab("https://duckduckgo.com");
        })));
        return bar
            .child(strip)
            .child(spacer())
            .child(mid(pane_chips(s, false)))
            .child(mid(button(k, "theme", "◐", true, |s| s.toggle_theme())))
            .child(mid(button(k, "settings-open", "⚙", true, |s| {
                s.open_settings()
            })));
    }
    // The tabs scroll sideways (wheel, shift+wheel, trackpad) inside their own strip, so many
    // tabs never push the group and settings buttons off the bar.
    let seen = s.tab_scroll.clone();
    let pos = s.tab_scroll.clone();
    let mut strip = row()
        .key("tab-strip")
        .grow(1.0)
        .min_w(0.0)
        .h(TAB_H)
        .gap(4.0)
        .items_end()
        .scroll_x()
        .on_scroll_offset(move |at| seen.set([at.offset[0], at.max[0]]))
        // A plain wheel turn scrolls the strip sideways; Shift is not needed.
        .on_wheel(move |_: &mut App, e: rune::WheelEvent, tx: &mut Tx| {
            if e.dx.abs() >= e.dy.abs() {
                return false;
            }
            let [at, max] = pos.get();
            tx.scroll_to_x("tab-strip", (at - e.dy).clamp(0.0, max));
            true
        });
    for (i, t) in ex.tabs().iter().enumerate() {
        let active = i == ex.active_index() && s.active_pane == crate::app::ActivePane::Files;
        if ex.partner_index() == Some(i) {
            continue; // shown as the second pane instead
        }
        let pinned = ex.is_pinned(t.id);
        let title = if pinned {
            format!("◆ {}", pane_title(t))
        } else {
            pane_title(t)
        };
        let id = t.id;
        strip = strip.child(
            el().key(format!("tab-{}", id.0))
                .role("tab")
                .label(title.clone())
                .px(14.0)
                .h(32.0)
                .corners([6.0, 6.0, 0.0, 0.0])
                .center()
                .fill(if active {
                    crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if active {
                    crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                } else {
                    c(&k.row_hover)
                })
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| {
                    s.show_pane(crate::app::ActivePane::Files);
                    s.activate_tab(id);
                })
                .on_drag(move |s: &mut App, d: &mut rune::Drag, _: &mut Tx| {
                    s.drag_tab(id, d.phase, d.dx, d.window_point())
                })
                .child(text(title).color(if active {
                    c(&k.text_primary)
                } else {
                    c(&k.text_secondary)
                })),
        );
    }
    for da in &s.disk_analyzers {
        let tab_id = da.id;
        let active = s.active_pane == crate::app::ActivePane::DiskAnalyzer(tab_id);
        let folder = da
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| da.root.display().to_string());
        let title = format!("DA: {folder}");
        strip = strip.child(
            row()
                .key(format!("pane-disk-analyzer-{tab_id}"))
                .role("tab")
                .label(title.clone())
                .pl(12.0)
                .pr(6.0)
                .h(32.0)
                .gap(6.0)
                .corners([6.0, 6.0, 0.0, 0.0])
                .items_center()
                .fill(if active {
                    crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if active {
                    crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                } else {
                    c(&k.row_hover)
                })
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| {
                    s.show_pane(crate::app::ActivePane::DiskAnalyzer(tab_id));
                })
                .child(text(title).color(if active {
                    c(&k.text_primary)
                } else {
                    c(&k.text_secondary)
                }))
                .child(
                    el().key(format!("pane-disk-analyzer-close-{tab_id}"))
                        .role("button")
                        .label("Close Disk Analyzer")
                        .size(16.0, 16.0)
                        .radius(4.0)
                        .center()
                        .hover_fill(c(&k.row_hover))
                        .on_press(move |s: &mut App| s.close_disk_analyzer(tab_id))
                        .child(text("×").color(c(&k.text_muted))),
                ),
        );
    }
    if s.plugin_ui.open {
        let active = s.active_pane == crate::app::ActivePane::PluginUi;
        let title = if s.plugin_ui.title.is_empty() {
            "Plugin".to_string()
        } else {
            s.plugin_ui.title.clone()
        };
        strip = strip.child(
            row()
                .key("pane-plugin-ui")
                .role("tab")
                .label(title.clone())
                .pl(12.0)
                .pr(6.0)
                .h(32.0)
                .gap(6.0)
                .corners([6.0, 6.0, 0.0, 0.0])
                .items_center()
                .fill(if active {
                    crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if active {
                    crate::glass::fill(s, &k.bg_secondary, Surface::Chrome)
                } else {
                    c(&k.row_hover)
                })
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut App| s.show_pane(crate::app::ActivePane::PluginUi))
                .child(text(title).color(if active {
                    c(&k.text_primary)
                } else {
                    c(&k.text_secondary)
                }))
                .child(
                    el().key("pane-plugin-ui-close")
                        .role("button")
                        .label("Close plugin pane")
                        .size(16.0, 16.0)
                        .radius(4.0)
                        .center()
                        .hover_fill(c(&k.row_hover))
                        .on_press(|s: &mut App| s.close_plugin_ui())
                        .child(text("×").color(c(&k.text_muted))),
                ),
        );
    }
    strip = strip.child(mid(button(k, "new-tab", "+", true, |s| {
        s.show_pane(crate::app::ActivePane::Files);
        s.dispatch(Command::NewTab)
    })));
    bar.child(strip)
        .child(mid(pane_chips(s, false)))
        .child(mid(crate::overlays::chip(
            k,
            "group".into(),
            &format!("Group: {}", ex.active().group.label()),
            ex.active().group != trailmix_core::group::GroupBy::None,
            |s| {
                s.run_command("view.group_next");
            },
        )))
        .child(mid(button(k, "theme", "◐", true, |s| s.toggle_theme())))
        .child(mid(button(k, "settings-open", "⚙", true, |s| {
            s.open_settings()
        })))
}

fn toolbar(s: &App) -> El {
    let k = &s.theme.tokens;
    let t = s.explorer.active();
    row()
        .w_full()
        .h(42.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .fill(crate::glass::fill(s, &k.bg_secondary, Surface::Chrome))
        .backdrop_blur(crate::glass::blur(s))
        .child(button(k, "back", "←", t.can_back(), |s| {
            s.dispatch(Command::Back)
        }))
        .child(button(k, "forward", "→", t.can_forward(), |s| {
            s.dispatch(Command::Forward)
        }))
        .child(button(k, "up", "↑", t.path().parent().is_some(), |s| {
            s.dispatch(Command::Up)
        }))
        .child(button(k, "refresh", "↻", true, |s| {
            s.dispatch(Command::Refresh)
        }))
        .child(address(s))
        .child(button(k, "split", "◫", true, |s| {
            s.dispatch(Command::ToggleSplit)
        }))
}

/// Shown when the Web Browser plugin's sandboxed WebView is open and visible.
fn webview_bar(s: &App) -> El {
    if !s.webview_visible {
        return el().key("webview-bar-hidden");
    }
    let k = &s.theme.tokens;
    row()
        .key("webview-bar")
        .w_full()
        .h(38.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .fill(crate::glass::fill(s, &k.bg_secondary, Surface::Chrome))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
        .child(button(k, "wv-back", "←", true, |s| {
            if let Some(wv) = s.active_webview_mut() {
                let _ = wv.go_back();
            }
        }))
        .child(button(k, "wv-forward", "→", true, |s| {
            if let Some(wv) = s.active_webview_mut() {
                let _ = wv.go_forward();
            }
        }))
        .child(button(k, "wv-reload", "↻", true, |s| {
            if let Some(wv) = s.active_webview_mut() {
                let _ = wv.reload();
            }
        }))
        .child(crate::overlays::chip(
            k,
            "wv-focus-url".into(),
            "URL",
            false,
            |s| {
                trailmix_webview::focus_owner();
                s.want_focus = Some(("wv-url".into(), 0));
            },
        ))
        .child(
            row()
                .grow(1.0)
                .h(26.0)
                .px(10.0)
                .radius(6.0)
                .items_center()
                .fill(c(&k.bg_recessed))
                .border(1.0, c(&k.border_subtle))
                .child(
                    ink(text_input(&s.webview_url, type_::BODY), k)
                        .key("wv-url")
                        .label("URL")
                        .single_line()
                        .w_full()
                        .on_edit(|s: &mut App| &mut s.webview_url)
                        .on_submit(|s: &mut App, _| {
                            let raw = s.webview_url.text.trim().to_string();
                            let url = if raw.contains("://") || raw.is_empty() {
                                raw
                            } else {
                                format!("https://{raw}")
                            };
                            if let Some(wv) = s.active_webview_mut() {
                                match wv.navigate(&url) {
                                    Ok(()) => {
                                        let cur = wv.current_url().to_string();
                                        if let Some(tab) = s.web_tabs.get_mut(s.web_active) {
                                            tab.url = cur.clone();
                                            tab.title = cur
                                                .strip_prefix("https://")
                                                .unwrap_or(&cur)
                                                .split(['/', '?', '#'])
                                                .next()
                                                .unwrap_or("Web")
                                                .trim_start_matches("www.")
                                                .to_string();
                                        }
                                        s.webview_url = rune::TextEdit::new(&cur);
                                        s.notice = None;
                                    }
                                    Err(e) => {
                                        s.notice = Some(format!("WebView blocked: {e}"));
                                    }
                                }
                            }
                        }),
                ),
        )
        .child(crate::overlays::chip(
            k,
            "wv-close".into(),
            "Close",
            false,
            |s| s.close_webview(),
        ))
}

/// Clickable breadcrumb; clicking the empty space after it (or Ctrl+L) edits the path as text.
fn address(s: &App) -> El {
    let k = &s.theme.tokens;
    let frame = row()
        .grow(1.0)
        .h(30.0)
        .px(6.0)
        .radius(8.0)
        .fill(c(&k.bg_recessed))
        .border(1.0, c(&k.border_subtle))
        .items_center();
    if s.editing_address {
        return frame.child(
            ink(text_input(&s.address, type_::BODY), k)
                .key("address-edit")
                .label("Path")
                .single_line()
                .grow(1.0)
                .on_edit(|s: &mut App| &mut s.address)
                .on_input_key(|s: &mut App, ev: &KeyEvent, _: &mut Tx| {
                    if ev.key == Key::Escape {
                        s.editing_address = false;
                        return true;
                    }
                    false
                })
                .on_submit(|s: &mut App, _| s.commit_address_edit()),
        );
    }
    let total = s.explorer.active().path().components().count();
    let mut crumbs = row().items_center().gap(2.0);
    let mut acc = PathBuf::new();
    for (i, comp) in s.explorer.active().path().components().enumerate() {
        acc.push(comp);
        let label = match comp {
            std::path::Component::RootDir => "/".to_string(),
            other => other.as_os_str().to_string_lossy().into_owned(),
        };
        if i > 0 {
            crumbs = crumbs.child(text("›").color(c(&k.text_muted)));
        }
        let target = acc.clone();
        crumbs = crumbs.child(
            el().key(format!("crumb-{i}"))
                .role("button")
                .label(label.clone())
                .px(6.0)
                .h(24.0)
                .radius(6.0)
                .center()
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App| s.dispatch(Command::Navigate(target.clone())))
                .child(text(label).color(if i + 1 == total {
                    c(&k.text_primary)
                } else {
                    c(&k.text_secondary)
                })),
        );
    }
    frame.child(crumbs).child(
        el().key("address-empty")
            .grow(1.0)
            .h_full()
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut App| s.begin_address_edit()),
    )
}

/// The tab a pane shows: the focused one, or (passive) the other half of the split.
pub(crate) fn tab_for(s: &App, passive: bool) -> &trailmix_explorer::Tab {
    if passive {
        s.explorer.partner().unwrap_or_else(|| s.explorer.active())
    } else {
        s.explorer.active()
    }
}

/// Clicking in the other pane first moves focus there, so every command then acts on it.
fn focus_pane(s: &mut App, passive: bool) {
    if passive {
        s.dispatch(Command::SwapPane);
    }
}

fn pane_title(t: &trailmix_explorer::Tab) -> String {
    t.path().file_name().map_or_else(
        || {
            trailmix_core::places::plain(t.path())
                .to_string_lossy()
                .into_owned()
        },
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Element keys follow the pane's side of the screen, not its focus, so focus moving between
/// panes never changes an element's identity (which would redraw it and drop hover state).
pub(crate) fn pk(s: &App, passive: bool, key: &str) -> String {
    let right = s.explorer.partner().is_some()
        && passive != (s.explorer.partner_index() < Some(s.explorer.active_index()));
    if right {
        format!("p-{key}")
    } else {
        key.to_string()
    }
}

/// The column header when there is a single pane (split panes carry their own).
fn unsplit_header(s: &App) -> El {
    if s.explorer.partner().is_none() {
        header(s, false)
    } else {
        el().key("no-header")
    }
}

/// One pane, or two side by side when split.
fn panes(s: &App, avail: f32) -> El {
    let k = &s.theme.tokens;
    if s.explorer.partner().is_none() {
        return list(s, false);
    }
    // Panes keep their screen positions when focus moves: the one whose tab comes first stays
    // on the left, whichever of the two is focused.
    let left_is_partner = s.explorer.partner_index() < Some(s.explorer.active_index());
    let ratio = s.split_ratio.clamp(0.15, 0.85);
    let one = |passive: bool| {
        let focused = !passive;
        let share = if passive == left_is_partner {
            ratio
        } else {
            1.0 - ratio
        };
        col()
            .key(pk(s, passive, "pane"))
            .grow(share * 2.0)
            .min_w(0.0)
            .min_h(0.0)
            .child(
                row()
                    .w_full()
                    .h(24.0)
                    .px(8.0)
                    .items_center()
                    .fill(if focused {
                        c(&k.bg_recessed)
                    } else {
                        c(&k.bg_secondary)
                    })
                    .gap(8.0)
                    .child(
                        text(pane_title(tab_for(s, passive)))
                            .color(if focused {
                                c(&k.accent)
                            } else {
                                c(&k.text_secondary)
                            })
                            .truncate()
                            .grow(1.0),
                    )
                    .child(crate::overlays::chip(
                        k,
                        pk(s, passive, "pane-group"),
                        &format!("Group: {}", tab_for(s, passive).group.label()),
                        tab_for(s, passive).group != trailmix_core::group::GroupBy::None,
                        move |s| {
                            focus_pane(s, passive);
                            s.run_command("view.group_next");
                        },
                    )),
            )
            .child(header(s, passive))
            .child(list(s, passive))
    };
    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(one(left_is_partner))
        .child(
            el().key("split-divider")
                .role("separator")
                .label("Resize panes")
                .w(7.0)
                .h_full()
                .cursor(Cursor::ResizeColumn)
                .center()
                .on_drag(
                    move |s: &mut App, d: &mut rune::Drag, _: &mut Tx| match d.phase {
                        rune::Phase::Down => d.data = s.split_ratio,
                        _ => s.split_ratio = (d.data + d.dx / avail.max(100.0)).clamp(0.15, 0.85),
                    },
                )
                .child(el().w(1.0).h_full().fill(c(&k.border_subtle))),
        )
        .child(one(!left_is_partner))
}

fn sort_arrow(s: &App, passive: bool, key: SortKey) -> &'static str {
    let sort = tab_for(s, passive).sort;
    match (sort.key == key, sort.dir) {
        (true, trailmix_core::SortDir::Asc) => " ▲",
        (true, trailmix_core::SortDir::Desc) => " ▼",
        _ => "",
    }
}

fn col_resize_handle(s: &App, passive: bool, id: String, default_w: f32) -> El {
    let k = &s.theme.tokens;
    let id_drag = id.clone();
    el().key(pk(s, passive, &format!("resize-col-{id}")))
        .role("separator")
        .label("Resize column")
        .w(6.0)
        .h_full()
        .cursor(Cursor::ResizeColumn)
        .center()
        .on_drag(
            move |s: &mut App, d: &mut rune::Drag, _: &mut Tx| match d.phase {
                rune::Phase::Down => d.data = s.col_width(&id_drag, default_w),
                rune::Phase::Move => {
                    s.set_col_width(id_drag.clone(), (d.data - d.dx).clamp(56.0, 420.0));
                }
                rune::Phase::Up => {
                    s.set_col_width(id_drag.clone(), (d.data - d.dx).clamp(56.0, 420.0));
                    s.save_settings();
                }
            },
        )
        .child(el().w(1.0).h(14.0).fill(c(&k.border_subtle)))
}

fn header(s: &App, passive: bool) -> El {
    if s.grid_for(tab_for(s, passive).path()) {
        return el();
    }
    let k = &s.theme.tokens;
    let cell = |key: &'static str, label: &str, sk: SortKey, w: Option<f32>, right: bool| {
        let e = el()
            .key(pk(s, passive, &format!("sort-{key}")))
            .role("button")
            .label(format!("Sort by {label}"))
            .h_full()
            .px(8.0)
            .items_center()
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut App| {
                focus_pane(s, passive);
                s.dispatch(Command::SortBy(sk))
            })
            .child(
                text(format!("{label}{}", sort_arrow(s, passive, sk)))
                    .font(type_::LABEL)
                    .color(c(&k.text_secondary)),
            );
        let e = if right {
            e.justify_end().pr(SIZE_GAP)
        } else {
            e
        };
        match w {
            Some(default_w) => row()
                .w(s.col_width(key, default_w))
                .h_full()
                .child(col_resize_handle(s, passive, key.to_string(), default_w))
                .child(e.grow(1.0).min_w(0.0)),
            None => e.grow(1.0),
        }
    };
    row()
        .w_full()
        .h(30.0)
        .px(6.0)
        .fill(crate::glass::fill(s, &k.bg_primary, Surface::Content))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
        .child(cell("name", "Name", SortKey::Name, None, false))
        .children(s.shown_plugin_columns().into_iter().map(|col| {
            let e = el()
                .key(pk(s, passive, &format!("col-{}", col.id)))
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .px(6.0)
                .items_center()
                .child(
                    text(col.title.clone())
                        .font(type_::LABEL)
                        .color(c(&k.text_secondary)),
                );
            let e = if col.right { e.justify_end() } else { e };
            row()
                .w(s.col_width(&col.id, col.width))
                .h_full()
                .child(col_resize_handle(s, passive, col.id.clone(), col.width))
                .child(e)
        }))
        .child(cell("size", "Size", SortKey::Size, Some(SIZE_W), true))
        .child(cell(
            "modified",
            "Modified",
            SortKey::Modified,
            Some(DATE_W),
            false,
        ))
        // Lines the columns up with the rows, which leave a side strip.
        .child(el().w(SCROLL_W))
}

fn list(s: &App, passive: bool) -> El {
    let k = &s.theme.tokens;
    let t = tab_for(s, passive);
    let body = if let Some(err) = &t.error {
        col()
            .w_full()
            .padding(24.0)
            .child(text(format!("Can't open this folder: {err}")).color(c(&k.danger_text)))
    } else if t.display_len() == 0 && !t.loading {
        col()
            .w_full()
            .padding(24.0)
            .child(text("This folder is empty").color(c(&k.text_secondary)))
    } else if s.grid_for(t.path()) {
        crate::grid::grid(s, passive)
    } else {
        col()
            .key(pk(s, passive, "rows"))
            // A focused row would take Space as a click; Space belongs to Quick Look.
            .on_key(|s: &mut App, ev: &rune::KeyEvent, _: &mut Tx| {
                matches!(&ev.key, rune::Key::Text(t) if t == " ") && crate::handle_key(s, ev)
            })
            .grow(1.0)
            .min_w(0.0)
            .growth(GrowthSpec::default())
            .virtual_rows(
                t.display_len(),
                ROW_H,
                // Row keys are entry ids, so rows keep their identity when the list is rebuilt.
                move |s: &App, i| match tab_for(s, passive).display_row(i) {
                    Some(trailmix_explorer::Row::Entry(e)) => {
                        Cow::Owned(pk(s, passive, &format!("{:x}", e.id.0)))
                    }
                    Some(trailmix_explorer::Row::Header { label, .. }) => {
                        Cow::Owned(pk(s, passive, &format!("group-{label}")))
                    }
                    None => Cow::Owned(pk(s, passive, &format!("tail-{i}"))),
                },
                move |s: &App, i| match tab_for(s, passive).display_row(i) {
                    Some(trailmix_explorer::Row::Entry(e)) => file_row(s, e, passive, i),
                    Some(trailmix_explorer::Row::Header {
                        label,
                        count,
                        collapsed,
                    }) => group_row(s, label, count, collapsed, passive),
                    None => el().w_full().h(ROW_H),
                },
            )
    };
    let side = usize::from(pk(s, passive, "") == "p-");
    let seen = s.scroll_pos[side].clone();
    let list_key = pk(s, passive, "list-scroll");
    let pos = s.scroll_pos[side].get();
    let scroller = col()
        .key(list_key.clone())
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset(move |at| {
            seen.set([at.offset[1], at.max[1], at.viewport[1]]);
        })
        .on_secondary_press(move |s: &mut App, press: PointerPress, _: &mut Tx| {
            focus_pane(s, passive);
            s.open_menu(press.x, press.y, Target::Background)
        })
        .on_drop_files(move |s: &mut App, files, tx: &mut Tx| {
            let dest = tab_for(s, passive).path().to_path_buf();
            let mv = tx.drop_operation() == Some(rune::DragOperation::Move);
            s.drop_into(dest, files, mv);
        })
        .child(body);
    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroller)
        .child(scrollbar(s, list_key, pos))
}

const SCROLL_W: f32 = 12.0;

/// An always-visible scroll bar: drag the thumb, or click the track to page toward the click.
/// `pos` is `[offset, max offset, viewport height]` as last reported by the list.
fn scrollbar(s: &App, list_key: String, pos: [f32; 3]) -> El {
    let k = &s.theme.tokens;
    let [offset, max, view_h] = pos;
    let track = col()
        .key(format!("{list_key}-bar"))
        .w(SCROLL_W)
        .h_full()
        .fill(crate::glass::fill(s, &k.bg_primary, Surface::Content));
    if max <= 0.5 || view_h <= 0.0 {
        return track; // everything fits: nothing to scroll
    }
    let content = view_h + max;
    let thumb_h = (view_h * view_h / content).clamp(28.0, view_h);
    let room = (view_h - thumb_h).max(1.0);
    let top = (offset / max).clamp(0.0, 1.0) * room;
    let (up_key, down_key) = (list_key.clone(), list_key.clone());
    let drag_key = list_key.clone();
    track
        .child(
            el().key(format!("{list_key}-bar-up"))
                .w_full()
                .h(top)
                .on_press_tx(move |_: &mut App, tx: &mut Tx| {
                    tx.scroll_bar_page(up_key.clone(), -1)
                }),
        )
        .child(
            el().key(format!("{list_key}-thumb"))
                .w_full()
                .h(thumb_h)
                .px(3.0)
                .cursor(Cursor::Pointer)
                .on_drag(
                    move |_: &mut App, d: &mut rune::Drag, tx: &mut Tx| match d.phase {
                        rune::Phase::Down => d.data = offset,
                        _ => {
                            let to = (d.data + d.dy * max / room).clamp(0.0, max);
                            tx.scroll_to_y(drag_key.clone(), to);
                        }
                    },
                )
                .child(
                    el().w_full()
                        .h_full()
                        .radius(3.0)
                        .fill(c(&k.text_secondary).alpha(0.55)),
                ),
        )
        .child(
            el().key(format!("{list_key}-bar-down"))
                .w_full()
                .grow(1.0)
                .on_press_tx(move |_: &mut App, tx: &mut Tx| {
                    tx.scroll_bar_page(down_key.clone(), 1)
                }),
        )
}

/// A heading above a group of entries.
fn group_row(s: &App, label: &str, count: usize, collapsed: bool, passive: bool) -> El {
    let k = &s.theme.tokens;
    let name = label.to_string();
    row()
        .key(pk(s, passive, &format!("group-row-{label}")))
        .role("heading")
        .label(label.to_string())
        .w_full()
        .h(ROW_H)
        .px(8.0)
        .gap(8.0)
        .items_end()
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App| {
            focus_pane(s, passive);
            s.dispatch(Command::ToggleGroup(name.clone()))
        })
        .child(text(if collapsed { "▸" } else { "▾" }).color(c(&k.text_muted)))
        .child(text(label.to_string()).color(c(&k.text_primary)))
        .child(text(format!("{count}")).color(c(&k.text_muted)))
}

fn file_row(s: &App, e: &trailmix_core::Entry, passive: bool, index: usize) -> El {
    let k = &s.theme.tokens;
    let t = tab_for(s, passive);
    let selected = t.selection.contains(&e.id);
    let id = e.id;
    let is_dir = e.kind == EntryKind::Dir;
    let size = if is_dir {
        if s.settings.show_folder_sizes {
            s.sizes
                .get(&e.path)
                .map_or_else(|| "…".to_string(), human_size)
        } else {
            String::new()
        }
    } else {
        human_size(e.size)
    };
    let category = if is_dir {
        trailmix_core::kind::Category::Folder
    } else {
        trailmix_core::kind::category_of_name(&e.name)
    };
    let marker = crate::icons::icon(k, category);
    let r = row()
        .key(pk(s, passive, &format!("row-{:x}", id.0)))
        .role("row")
        .label(e.name.clone())
        .w_full()
        .h(ROW_H)
        .px(8.0)
        .radius(6.0)
        .items_center()
        .fill(if s.drop_over.as_deref() == Some(e.path.as_path()) {
            c(&k.accent).alpha(0.28)
        } else if selected {
            c(&k.row_selected_bg)
        } else if s.settings.color_code_rows && index % 2 == 1 {
            c(&k.row_zebra)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if selected {
            c(&k.row_selected_bg)
        } else {
            c(&k.row_hover)
        })
        .border(
            1.0,
            if selected {
                c(&k.row_selected_border)
            } else {
                Color::TRANSPARENT
            },
        )
        .child(
            row()
                .grow(1.0)
                .gap(8.0)
                .items_center()
                .child(marker)
                .child(name_cell(s, e))
                .children(crate::tags::dot(s, &e.path, 9.0))
                .child(
                    // Like Explorer: right-click on the name opens the file's menu, on the empty
                    // part of an unselected row opens the folder menu (New, Paste, …). When the
                    // row is already selected (e.g. left-click then right-click in the same spot),
                    // keep it selected and open its own menu.
                    el().grow(1.0).h_full().on_secondary_press(
                        move |s: &mut App, press: PointerPress, _: &mut Tx| {
                            focus_pane(s, passive);
                            let target = if tab_for(s, passive).selection.contains(&id) {
                                Target::Entry(id)
                            } else {
                                Target::Background
                            };
                            s.open_menu(press.x, press.y, target)
                        },
                    ),
                ),
        )
        .children(s.shown_plugin_columns().into_iter().map(|col| {
            let cell = el()
                .w(s.col_width(&col.id, col.width))
                .h_full()
                .px(8.0)
                .items_center()
                .child(crate::ui::mono(
                    s.cell(&col.id, e).unwrap_or("").to_string(),
                    c(&k.text_secondary),
                    12.0,
                ));
            if col.right { cell.justify_end() } else { cell }
        }))
        .child(
            el().w(s.col_width("size", SIZE_W))
                .h_full()
                .pr(SIZE_GAP)
                .items_center()
                .justify_end()
                .child(crate::ui::mono(size, c(&k.text_secondary), 12.0)),
        )
        .child(
            el().w(s.col_width("modified", DATE_W))
                .h_full()
                .px(8.0)
                .items_center()
                .child(crate::ui::mono(
                    format_time(e.modified),
                    c(&k.text_secondary),
                    12.0,
                )),
        );
    let r = entry_events(r, passive, id);
    if !is_dir {
        return r;
    }
    folder_drop_target(r, e.path.clone())
}

/// Press, right-click, drag-out and double-click behaviour shared by list rows and grid tiles.
pub(crate) fn entry_events(r: El, passive: bool, id: trailmix_core::EntryId) -> El {
    r.focusable(true)
        .on_press_tx(move |s: &mut App, tx: &mut Tx| {
            focus_pane(s, passive);
            // Ctrl/Cmd-click toggles a row, Shift-click extends from the anchor.
            let m = tx.mods();
            s.dispatch(Command::Select(if m.shift {
                Select::RangeTo(id)
            } else if m.ctrl || m.cmd {
                Select::Toggle(id)
            } else {
                Select::Only(id)
            }))
        })
        .on_secondary_press(move |s: &mut App, press: PointerPress, _: &mut Tx| {
            focus_pane(s, passive);
            s.open_menu(press.x, press.y, Target::Entry(id))
        })
        .drag_out(move |s: &App| {
            // Drag the whole selection when this row is part of it, otherwise just this row.
            let t = tab_for(s, passive);
            let picked = if t.selection.contains(&id) {
                t.selected_paths()
            } else {
                t.visible()
                    .filter(|e| e.id == id)
                    .map(|e| e.path.clone())
                    .collect()
            };
            let item = picked.into_iter().fold(rune::DragItem::new(), |i, p| {
                i.file(trailmix_core::places::plain(&p))
            });
            (!item.is_empty()).then(|| item.within_app())
        })
        .on_double_press(move |s: &mut App| {
            focus_pane(s, passive);
            s.dispatch(Command::Select(Select::Only(id)));
            s.dispatch(Command::OpenFocused);
        })
}

/// A folder takes drops into itself (the innermost target wins over the pane's).
pub(crate) fn folder_drop_target(r: El, path: std::path::PathBuf) -> El {
    let (dest, over) = (path.clone(), path);
    r.on_drop_files(move |s: &mut App, files, tx: &mut Tx| {
        s.drop_over = None;
        let mv = tx.drop_operation() == Some(rune::DragOperation::Move);
        s.drop_into(dest.clone(), files, mv);
    })
    .on_drop_hover(move |s: &mut App, on, _: &mut Tx| {
        if on {
            s.drop_over = Some(over.clone());
        } else if s.drop_over.as_deref() == Some(over.as_path()) {
            s.drop_over = None;
        }
    })
}

/// The name, or the rename box when this entry is being renamed.
fn name_cell(s: &App, e: &trailmix_core::Entry) -> El {
    let k = &s.theme.tokens;
    if s.explorer.active().renaming != Some(e.id) {
        return text(e.name.clone()).color(c(&k.text_primary));
    }
    row()
        .grow(1.0)
        .h(26.0)
        .px(8.0)
        .radius(6.0)
        .items_center()
        .fill(crate::glass::fill(s, &k.bg_elevated, Surface::Elevated))
        .border(1.5, c(&k.accent))
        .child(
            ink(text_input(&s.rename_edit, type_::BODY), k)
                .key("rename-edit")
                .label("New name")
                .single_line()
                .w_full()
                .on_edit(|s: &mut App| &mut s.rename_edit)
                .on_input_key(|s: &mut App, ev: &KeyEvent, _: &mut Tx| {
                    if ev.key == Key::Escape {
                        s.dispatch(Command::CancelRename);
                        return true;
                    }
                    false
                })
                .on_submit(|s: &mut App, _| {
                    let name = s.rename_edit.text.clone();
                    s.dispatch(Command::CommitRename(name));
                }),
        )
}

fn small_button(k: &Tokens, key: &str, label: &str, f: impl Fn(&mut App) + 'static) -> El {
    el().key(key.to_string())
        .role("button")
        .label(label.to_string())
        .px(10.0)
        .h(26.0)
        .radius(6.0)
        .center()
        .fill(c(&k.bg_recessed))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(f)
        .child(text(label.to_string()).color(c(&k.text_primary)))
}

/// Shown while a copy or move waits for the user to decide about a name clash.
fn conflict_banner(s: &App) -> El {
    let Some(cf) = &s.conflict else {
        return el().key("conflict-none");
    };
    let k = &s.theme.tokens;
    let name = cf
        .existing
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let where_ = cf
        .existing
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let ask = |key: &'static str, label: &str, r: Resolution, all: bool| {
        small_button(k, key, label, move |s: &mut App| s.answer_conflict(r, all))
    };
    col()
        .key("conflict")
        .shrink_by(0.0)
        .role("alertdialog")
        .label(format!("{name} already exists"))
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .fill(c(&k.accent).alpha(0.16))
        .child(text(format!("“{name}” already exists in {where_}")).color(c(&k.text_primary)))
        .child(
            row()
                .gap(6.0)
                .child(ask("cf-replace", "Replace", Resolution::Replace, false))
                .child(ask("cf-skip", "Skip", Resolution::Skip, false))
                .child(ask(
                    "cf-both",
                    "Keep both (rename)",
                    Resolution::KeepBoth,
                    false,
                ))
                .children(
                    cf.dirs
                        .then(|| ask("cf-merge", "Merge", Resolution::Merge, false)),
                )
                .children(
                    cf.dirs
                        .then(|| ask("cf-merge-all", "Merge all", Resolution::Merge, true)),
                )
                .child(ask(
                    "cf-replace-all",
                    "Replace all",
                    Resolution::Replace,
                    true,
                ))
                .child(ask("cf-skip-all", "Skip all", Resolution::Skip, true))
                .child(ask("cf-cancel", "Cancel", Resolution::Cancel, false)),
        )
}

fn job_panel(s: &App) -> El {
    let k = &s.theme.tokens;
    let mut panel = col().key("jobs").w_full();
    for j in &s.jobs {
        let frac = if j.progress.bytes_total == 0 {
            0.0
        } else {
            (j.progress.bytes_done as f32 / j.progress.bytes_total as f32).clamp(0.0, 1.0)
        };
        let id = j.id;
        panel = panel.child(
            row()
                .key(format!("job-{id}"))
                .w_full()
                .h(32.0)
                .px(12.0)
                .gap(10.0)
                .items_center()
                .fill(crate::glass::fill(s, &k.bg_secondary, Surface::Chrome))
                .backdrop_blur(crate::glass::blur(s))
                .child(text(j.label.clone()).color(c(&k.text_primary)))
                .child(
                    el().w(160.0)
                        .h(6.0)
                        .radius(3.0)
                        .fill(c(&k.border_subtle))
                        .child(el().w(160.0 * frac).h(6.0).radius(3.0).fill(c(&k.accent))),
                )
                .child(
                    text(format!(
                        "{} of {}",
                        human_size(j.progress.bytes_done),
                        human_size(j.progress.bytes_total)
                    ))
                    .color(c(&k.text_secondary)),
                )
                .child(spacer())
                .child(small_button(
                    k,
                    &format!("job-cancel-{id}"),
                    "Cancel",
                    move |s: &mut App| s.cancel_job(id),
                )),
        );
    }
    panel
}

fn status_bar(s: &App) -> El {
    let k = &s.theme.tokens;
    let t = s.explorer.active();
    let n = t.visible_len();
    let mut msg = format!("{n} item{}", if n == 1 { "" } else { "s" });
    if !t.selection.is_empty() {
        msg.push_str(&format!("  ·  {} selected", t.selection.len()));
    }
    if t.loading {
        msg.push_str("  ·  loading…");
    }
    let bar = row()
        .w_full()
        .h(26.0)
        .px(12.0)
        .gap(16.0)
        .items_center()
        .fill(crate::glass::fill(s, &k.bg_window, Surface::Chrome))
        .backdrop_blur(crate::glass::blur(s))
        .border_sides([1.0, 0.0, 0.0, 0.0], c(&k.border_subtle))
        .child(text(msg).font(type_::LABEL).color(c(&k.text_secondary)));
    let bar = match &s.info {
        Some(i) => bar.child(text(i.clone()).color(c(&k.text_primary))),
        None => bar,
    };
    let bar = match &s.notice {
        Some(n) => bar.child(text(n.clone()).color(c(&k.danger_text))),
        None => bar,
    };
    match &s.update {
        crate::update::Update::Idle => bar,
        crate::update::Update::Downloading(r) => bar.child(
            text(format!("Downloading {}…", r.version))
                .font(type_::LABEL)
                .color(c(&k.accent)),
        ),
        crate::update::Update::Ready(r, _) => bar.child(
            el().key("update-install")
                .role("button")
                .label(format!("Install update {}", r.version))
                .px(8.0)
                .h(20.0)
                .radius(6.0)
                .center()
                .fill(c(&k.accent).alpha(0.18))
                .hover_fill(c(&k.accent).alpha(0.3))
                .cursor(Cursor::Pointer)
                .focusable(true)
                .on_press(|s: &mut App| s.install_update())
                .child(
                    text(format!("Update {} ready · Install now", r.version))
                        .font(type_::LABEL)
                        .color(c(&k.accent)),
                ),
        ),
        crate::update::Update::Available(r) => bar.child(
            el().key("update-install")
                .role("button")
                .label(format!("Install update {}", r.version))
                .px(8.0)
                .h(20.0)
                .radius(6.0)
                .center()
                .fill(c(&k.accent).alpha(0.18))
                .hover_fill(c(&k.accent).alpha(0.3))
                .cursor(Cursor::Pointer)
                .focusable(true)
                .on_press(|s: &mut App| s.install_update())
                .child(
                    text(format!("Update to {} available · Install", r.version))
                        .font(type_::LABEL)
                        .color(c(&k.accent)),
                ),
        ),
    }
}

const MENU_W: f32 = 236.0;
const MENU_ROW: f32 = 28.0;
const MENU_SEP: f32 = 9.0;
const MENU_PAD: f32 = 4.0;
/// Outer radius; hover items are `MENU_RADIUS - MENU_PAD` = 6 so the corners nest.
const MENU_RADIUS: f32 = 10.0;

fn menu_height(items: &[MenuItem]) -> f32 {
    MENU_PAD * 2.0
        + items
            .iter()
            .map(|i| {
                if matches!(i, MenuItem::Separator) {
                    MENU_SEP
                } else {
                    MENU_ROW
                }
            })
            .sum::<f32>()
}

/// Keeps a popup of `size` inside the window with a small margin.
fn keep_inside(x: f32, y: f32, size: (f32, f32), window: (f32, f32)) -> (f32, f32) {
    (
        (x.min(window.0 - size.0 - 4.0)).max(4.0),
        (y.min(window.1 - size.1 - 4.0)).max(4.0),
    )
}

#[allow(clippy::too_many_arguments)]
fn menu_row(
    k: &Tokens,
    key: String,
    label: &str,
    shortcut: &str,
    enabled: bool,
    danger: bool,
    submenu: bool,
    label_scroll: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, f32>>>,
    f: impl Fn(&mut App) + 'static,
) -> El {
    let fg = if !enabled {
        c(&k.text_muted)
    } else if danger {
        c(&k.danger_text)
    } else {
        c(&k.text_primary)
    };
    let scroll_key = format!("{key}-label");
    let watch_key = scroll_key.clone();
    let mut r = row()
        .key(key)
        .role("menuitem")
        .label(label.to_string())
        .w_full()
        .h(MENU_ROW)
        .px(10.0)
        .py(6.0)
        .radius(MENU_RADIUS - MENU_PAD)
        .items_center()
        .gap(8.0)
        .hover_fill(if danger && enabled {
            c(&k.danger_hover_bg)
        } else {
            c(&k.row_hover)
        })
        .child(
            row()
                .key(scroll_key)
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .items_center()
                .scroll_x()
                .scroll_edge_fade(10.0)
                .on_scroll_offset(move |at| {
                    let mut map = label_scroll.borrow_mut();
                    if at.max[0] > 1.0 {
                        map.insert(watch_key.clone(), at.max[0]);
                    } else {
                        map.remove(&watch_key);
                    }
                })
                .child(text(label.to_string()).color(fg)),
        );
    if !shortcut.is_empty() {
        r = r.child(crate::ui::mono(shortcut, c(&k.text_muted), 11.0));
    }
    if submenu {
        r = r.child(text("▸").color(fg));
    }
    if enabled {
        r.focusable(true).cursor(Cursor::Pointer).on_press(f)
    } else {
        r.hit().cursor(Cursor::NotAllowed)
    }
}

fn menu_panel(s: &App, k: &Tokens, key: &str, x: f32, y: f32, height: f32, rows: Vec<El>) -> El {
    let panel = col()
        .key(key.to_string())
        .role("menu")
        .absolute(x, y)
        .w(MENU_W)
        .h(height)
        .padding(MENU_PAD)
        .radius(MENU_RADIUS)
        .fill(crate::glass::fill(s, &k.bg_elevated, Surface::Elevated))
        .backdrop_blur(crate::glass::blur(s))
        .children(rows);
    crate::glass::float(s, panel, MENU_RADIUS, MENU_W)
}

/// The right-click menu. Empty (and free) when closed. A transparent layer behind it closes it
/// on any outside click.
fn context_menu(s: &App, window: (f32, f32)) -> El {
    let Some(m) = &s.menu else { return el() };
    let k = &s.theme.tokens;
    let height = menu_height(&m.items);
    let (x, y) = keep_inside(m.x, m.y, (MENU_W, height), window);
    let mut rows = Vec::new();
    let mut open_with_y = y;
    let mut cursor = y + MENU_PAD;
    for (i, item) in m.items.iter().enumerate() {
        match item {
            MenuItem::Separator => {
                rows.push(
                    el().key(format!("menu-sep-{i}"))
                        .w_full()
                        .h(MENU_SEP)
                        .px(6.0)
                        .items_center()
                        .child(el().w_full().h(1.0).fill(c(&k.border_subtle))),
                );
                cursor += MENU_SEP;
            }
            MenuItem::Action {
                action,
                label,
                shortcut,
                enabled,
                danger,
            } => {
                let a = *action;
                if a == MenuAction::OpenWith {
                    open_with_y = cursor;
                }
                let key = format!("menu-{}", format!("{a:?}").to_lowercase());
                let on = move |s: &mut App| {
                    if a == MenuAction::OpenWith {
                        s.show_open_with()
                    } else {
                        s.menu_pick(a)
                    }
                };
                let mut r = menu_row(
                    k,
                    key,
                    label,
                    shortcut,
                    *enabled,
                    *danger,
                    a == MenuAction::OpenWith,
                    m.label_scroll.clone(),
                    on,
                );
                if m.hot == Some(i) {
                    r = r.fill(c(&k.border_subtle));
                }
                rows.push(r);
                cursor += MENU_ROW;
            }
        }
    }
    let mut layer = el()
        .key("menu-layer")
        .absolute(0.0, 0.0)
        .w(window.0)
        .h(window.1)
        .on_press(|s: &mut App| s.close_menu())
        .on_secondary_press(|s: &mut App, _: PointerPress, _: &mut Tx| s.close_menu())
        .child(menu_panel(s, k, "context-menu", x, y, height, rows));
    if m.sub_open {
        let mut sub = Vec::new();
        for (i, app) in m.apps.iter().take(12).enumerate() {
            let id = app.id.clone();
            sub.push(menu_row(
                k,
                format!("menu-app-{i}"),
                &app.name,
                "",
                true,
                false,
                false,
                m.label_scroll.clone(),
                move |s: &mut App| s.menu_open_with(Some(id.clone())),
            ));
        }
        if m.chooser {
            sub.push(menu_row(
                k,
                "menu-choose".into(),
                "Choose another app…",
                "",
                true,
                false,
                false,
                m.label_scroll.clone(),
                |s: &mut App| s.menu_open_with(None),
            ));
        }
        if sub.is_empty() {
            sub.push(menu_row(
                k,
                "menu-no-apps".into(),
                "No apps found",
                "",
                false,
                false,
                false,
                m.label_scroll.clone(),
                |_| {},
            ));
        }
        let sub_h = MENU_PAD * 2.0 + MENU_ROW * sub.len() as f32;
        // Beside the menu, or on its left when there is no room.
        let sx = if x + MENU_W * 2.0 + 8.0 <= window.0 {
            x + MENU_W + 2.0
        } else {
            (x - MENU_W - 2.0).max(4.0)
        };
        let (sx, sy) = keep_inside(sx, open_with_y - MENU_PAD, (MENU_W, sub_h), window);
        layer = layer.child(menu_panel(s, k, "open-with-menu", sx, sy, sub_h, sub));
    }
    layer
}

fn properties_panel(s: &App, window: (f32, f32)) -> El {
    let Some(p) = &s.props else {
        return el().key("props-none");
    };
    let k = &s.theme.tokens;
    let d = &p.details;
    let line = |label: &str, value: String| {
        row()
            .gap(12.0)
            .child(
                el().w(90.0)
                    .child(text(label.to_string()).color(c(&k.text_secondary))),
            )
            .child(text(value).color(c(&k.text_primary)))
    };
    let when = |t| {
        let v = format_time(t);
        if v.is_empty() { "—".to_string() } else { v }
    };
    let size = format!(
        "{} ({} bytes){}",
        human_size(d.size),
        d.size,
        if d.done { "" } else { "  counting…" }
    );
    let w = (window.0 - 32.0).clamp(300.0, 480.0);
    let (props_x, props_y) = crate::ui::dialog_origin(
        s,
        "props",
        ((window.0 - w) / 2.0, (window.1 / 2.0 - 190.0).max(24.0)),
        (w, 220.0),
        window,
    );
    let mut body = col()
        .key("properties")
        .role("dialog")
        .label("Properties")
        .absolute(props_x, props_y)
        .w(w)
        .px(16.0)
        .py(14.0)
        .gap(6.0)
        .radius(10.0)
        .fill(crate::glass::fill(s, &k.bg_elevated, Surface::Elevated))
        .backdrop_blur(crate::glass::blur(s));
    body = crate::glass::float(s, body, 10.0, w);
    body = body.child(crate::ui::drag_handle(
        row()
            .items_center()
            .child(
                text(if d.title.is_empty() {
                    "Properties".to_string()
                } else {
                    d.title.clone()
                })
                .font(type_::TITLE)
                .color(c(&k.text_primary)),
            )
            .child(spacer())
            .child(small_button(k, "props-close", "Close", |s: &mut App| {
                s.close_properties()
            })),
        "props",
    ));
    body = body.child(line("Type", d.kind.clone()));
    if let Some(loc) = &d.location {
        body = body.child(line("Location", loc.clone()));
    }
    if let Some(t) = &d.link_target {
        body = body.child(line("Points to", t.clone()));
    }
    body = body.child(line("Size", size));
    if d.kind == "Folder" || d.kind == "Multiple items" {
        body = body.child(line("Contains", format!("{} items", d.items)));
    }
    body = body
        .child(line("Created", when(d.created)))
        .child(line("Modified", when(d.modified)));
    if !d.breakdown.is_empty() {
        body = body.child(crate::ui::hrule(c(&k.border_subtle)));
        let biggest = d.breakdown.iter().map(|b| b.1).max().unwrap_or(1).max(1);
        for (name, bytes, is_dir) in &d.breakdown {
            let share = (*bytes as f32 / biggest as f32).clamp(0.0, 1.0);
            body = body.child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        el().w(150.0).child(
                            text(if *is_dir {
                                format!("{name}/")
                            } else {
                                name.clone()
                            })
                            .color(if *is_dir {
                                c(&k.folder)
                            } else {
                                c(&k.text_primary)
                            })
                            .truncate(),
                        ),
                    )
                    .child(
                        el().grow(1.0).h(8.0).radius(4.0).child(
                            el().w_frac(share.max(0.02))
                                .h(8.0)
                                .radius(4.0)
                                .fill(c(&k.accent).alpha(0.7)),
                        ),
                    )
                    .child(el().w(70.0).justify_end().child(crate::ui::mono(
                        human_size(*bytes),
                        c(&k.text_secondary),
                        12.0,
                    ))),
            );
        }
        if d.breakdown_more > 0 {
            body =
                body.child(text(format!("…and {} more", d.breakdown_more)).color(c(&k.text_muted)));
        }
    }
    if p.file.is_some() {
        use crate::app::Checksum;
        body = match &p.checksum {
            Checksum::Idle => body.child(line("SHA-256", String::new()).child(small_button(
                k,
                "props-checksum",
                "Calculate",
                |s: &mut App| s.start_checksum(),
            ))),
            Checksum::Working => body.child(line("SHA-256", "calculating…".into())),
            Checksum::Failed => body.child(line("SHA-256", "could not read the file".into())),
            Checksum::Done(hex) => {
                let copy = hex.clone();
                body.child(text("SHA-256").color(c(&k.text_secondary)))
                    .child(
                        text(hex.clone())
                            .color(c(&k.text_primary))
                            .wrap_anywhere()
                            .selectable(true),
                    )
                    .child(small_button(
                        k,
                        "props-checksum-copy",
                        "Copy checksum",
                        move |s: &mut App| {
                            s.clipboard_out = Some(copy.clone());
                            s.info = Some("Checksum copied".into());
                        },
                    ))
            }
        };
    }
    if d.read_only {
        body = body.child(line("Attributes", "Read-only".into()));
    }
    if d.unreadable > 0 {
        body = body.child(
            text(format!(
                "{} item(s) could not be read, so the totals may be low",
                d.unreadable
            ))
            .color(c(&k.danger_text)),
        );
    }
    crate::overlays::scrim(s, "props-layer", window)
        .modal(true, |s: &mut App| s.close_properties())
        .child(body)
}

/// The preview that follows the pointer while a tab is dragged; it says so when letting go
/// would open the tab in a window of its own.
fn tab_ghost(s: &App) -> El {
    let Some((title, x, y, outside)) = s.tab_ghost.clone() else {
        return el();
    };
    let k = &s.theme.tokens;
    let label = if outside {
        format!("{title} — release to open in a new window")
    } else {
        title
    };
    el().absolute(x + 8.0, y + 8.0)
        .px(12.0)
        .py(6.0)
        .corners([6.0; 4])
        .fill(c(&k.bg_secondary))
        .child(text(label).color(c(&k.text_primary)))
}
