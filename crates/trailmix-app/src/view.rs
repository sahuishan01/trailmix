//! Views: pure functions of `App`. No file logic lives here.

use crate::app::App;
use rune::color::{self, Color};
use rune::tok::type_;
use rune::{Cx, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Tx, col, el, row, spacer, text, text_input};
use std::borrow::Cow;
use std::path::PathBuf;
use trailmix_core::fmt::{format_time, human_size};
use trailmix_core::{EntryKind, SortKey};
use trailmix_explorer::{Command, Select};
use trailmix_theme::{Hex, Tokens};

const ROW_H: f32 = 28.0;
const SIZE_W: f32 = 90.0;
const DATE_W: f32 = 150.0;

fn c(h: &Hex) -> Color {
    color::hex(&h.0).unwrap_or(Color::TRANSPARENT)
}

pub fn view(s: &App, _: &mut Cx<App>) -> El {
    let k = &s.theme.tokens;
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(c(&k.bg))
        .child(tab_bar(s))
        .child(toolbar(s))
        .child(header(s))
        .child(list(s))
        .child(status_bar(s))
}

fn button(k: &Tokens, key: &str, label: &str, enabled: bool, f: impl Fn(&mut App) + 'static) -> El {
    let b = el()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .size(30.0, 28.0)
        .radius(6.0)
        .center()
        .child(text(label.to_string()).color(if enabled { c(&k.text) } else { c(&k.text_muted).alpha(0.5) }));
    if enabled { b.focusable(true).on_press(f) } else { b }
}

fn tab_bar(s: &App) -> El {
    let k = &s.theme.tokens;
    let ex = &s.explorer;
    let mut bar = row().w_full().h(36.0).px(8.0).gap(4.0).fill(c(&k.surface)).items_center();
    for (i, t) in ex.tabs().iter().enumerate() {
        let active = i == ex.active_index();
        let title = t.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| t.path().to_string_lossy().into_owned());
        let id = t.id;
        bar = bar.child(
            el()
                .key(format!("tab-{}", id.0))
                .role("tab")
                .label(title.clone())
                .px(12.0)
                .h(28.0)
                .radius(6.0)
                .center()
                .fill(if active { c(&k.bg) } else { Color::TRANSPARENT })
                .focusable(true)
                .on_press(move |s: &mut App| s.activate_tab(id))
                .child(text(title).color(if active { c(&k.text) } else { c(&k.text_muted) })),
        );
    }
    bar.child(button(k, "new-tab", "+", true, |s| s.dispatch(Command::NewTab)))
        .child(spacer())
        .child(button(k, "theme", "◐", true, |s| s.toggle_theme()))
}

fn toolbar(s: &App) -> El {
    let k = &s.theme.tokens;
    let t = s.explorer.active();
    row()
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .fill(c(&k.bg))
        .child(button(k, "back", "←", t.can_back(), |s| s.dispatch(Command::Back)))
        .child(button(k, "forward", "→", t.can_forward(), |s| s.dispatch(Command::Forward)))
        .child(button(k, "up", "↑", t.path().parent().is_some(), |s| s.dispatch(Command::Up)))
        .child(button(k, "refresh", "↻", true, |s| s.dispatch(Command::Refresh)))
        .child(address(s))
}

/// Clickable breadcrumb; clicking the empty space after it (or Ctrl+L) edits the path as text.
fn address(s: &App) -> El {
    let k = &s.theme.tokens;
    let frame = row().grow(1.0).h(30.0).px(6.0).radius(6.0).fill(c(&k.surface)).items_center();
    if s.editing_address {
        return frame.child(
            text_input(&s.address, type_::BODY)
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
            el()
                .key(format!("crumb-{i}"))
                .role("button")
                .label(label.clone())
                .px(6.0)
                .h(24.0)
                .radius(4.0)
                .center()
                .focusable(true)
                .on_press(move |s: &mut App| s.dispatch(Command::Navigate(target.clone())))
                .child(text(label).color(c(&k.text))),
        );
    }
    frame.child(crumbs).child(el().key("address-empty").grow(1.0).h_full().on_press(|s: &mut App| s.begin_address_edit()))
}

fn sort_arrow(s: &App, key: SortKey) -> &'static str {
    let sort = s.explorer.active().sort;
    match (sort.key == key, sort.dir) {
        (true, trailmix_core::SortDir::Asc) => " ▲",
        (true, trailmix_core::SortDir::Desc) => " ▼",
        _ => "",
    }
}

fn header(s: &App) -> El {
    let k = &s.theme.tokens;
    let cell = |key: &'static str, label: &str, sk: SortKey, w: Option<f32>| {
        let e = el()
            .key(format!("sort-{key}"))
            .role("button")
            .label(format!("Sort by {label}"))
            .h_full()
            .px(8.0)
            .items_center()
            .focusable(true)
            .on_press(move |s: &mut App| s.dispatch(Command::SortBy(sk)))
            .child(text(format!("{label}{}", sort_arrow(s, sk))).color(c(&k.text_muted)));
        match w {
            Some(w) => e.w(w),
            None => e.grow(1.0),
        }
    };
    row()
        .w_full()
        .h(28.0)
        .px(8.0)
        .fill(c(&k.surface))
        .child(cell("name", "Name", SortKey::Name, None))
        .child(cell("size", "Size", SortKey::Size, Some(SIZE_W)))
        .child(cell("modified", "Modified", SortKey::Modified, Some(DATE_W)))
}

fn list(s: &App) -> El {
    let k = &s.theme.tokens;
    let t = s.explorer.active();
    let body = if let Some(err) = &t.error {
        col().w_full().padding(24.0).child(text(format!("Can't open this folder: {err}")).color(c(&k.danger)))
    } else if t.visible_len() == 0 && !t.loading {
        col().w_full().padding(24.0).child(text("This folder is empty").color(c(&k.text_muted)))
    } else {
        col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
            t.visible_len(),
            ROW_H,
            // Row keys are entry ids, so rows keep their identity when the list is rebuilt.
            |s: &App, i| match s.explorer.active().visible_at(i) {
                Some(e) => Cow::Owned(format!("{:x}", e.id.0)),
                None => Cow::Borrowed(""),
            },
            |s: &App, i| match s.explorer.active().visible_at(i) {
                Some(e) => file_row(s, e),
                None => el(),
            },
        )
    };
    col().key("list-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body)
}

fn file_row(s: &App, e: &trailmix_core::Entry) -> El {
    let k = &s.theme.tokens;
    let t = s.explorer.active();
    let selected = t.selection.contains(&e.id);
    let id = e.id;
    let is_dir = e.kind == EntryKind::Dir;
    let size = if is_dir { String::new() } else { human_size(e.size) };
    let marker = el().size(10.0, 10.0).radius(if is_dir { 2.0 } else { 5.0 }).fill(if is_dir { c(&k.accent) } else { c(&k.text_muted) });
    row()
        .key(format!("row-{:x}", id.0))
        .role("row")
        .label(e.name.clone())
        .w_full()
        .h(ROW_H)
        .px(8.0)
        .items_center()
        .fill(if selected { c(&k.accent).alpha(0.22) } else { Color::TRANSPARENT })
        .focusable(true)
        .on_press(move |s: &mut App| s.dispatch(Command::Select(Select::Only(id))))
        .on_double_press(move |s: &mut App| {
            s.dispatch(Command::Select(Select::Only(id)));
            s.dispatch(Command::OpenFocused);
        })
        .child(row().grow(1.0).gap(8.0).items_center().child(marker).child(text(e.name.clone()).color(c(&k.text))))
        .child(el().w(SIZE_W).px(8.0).child(text(size).color(c(&k.text_muted))))
        .child(el().w(DATE_W).px(8.0).child(text(format_time(e.modified)).color(c(&k.text_muted))))
}

fn status_bar(s: &App) -> El {
    let k = &s.theme.tokens;
    let t = s.explorer.active();
    let mut msg = format!("{} items", t.visible_len());
    if !t.selection.is_empty() {
        msg.push_str(&format!("  ·  {} selected", t.selection.len()));
    }
    if t.loading {
        msg.push_str("  ·  loading…");
    }
    row().w_full().h(26.0).px(12.0).items_center().fill(c(&k.surface)).child(text(msg).color(c(&k.text_muted)))
}
