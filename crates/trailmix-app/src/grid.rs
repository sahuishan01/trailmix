//! The thumbnail grid: the same entries as the list, laid out as tiles. Images show a thumbnail
//! (decoded by Rune's image cache at tile size, only for what is on screen); everything else
//! shows its type icon.

use crate::app::App;
use crate::view::{c, entry_events, folder_drop_target, pk, tab_for};
use rune::color::Color;
use rune::tok::type_;
use rune::{El, SurfaceFit, col, el, row, text};
use std::borrow::Cow;
use trailmix_core::{EntryKind, kind::Category};
use trailmix_explorer::Row;

pub const TILE_W: f32 = 112.0;
pub const TILE_H: f32 = 116.0;
const THUMB: f32 = 88.0;
/// Images bigger than this are not decoded for a thumbnail.
const MAX_THUMB_SOURCE: u64 = 40 * 1024 * 1024;

/// How many tiles fit across the pane the list is in.
pub fn columns(s: &App, passive: bool) -> usize {
    let win = s.win_size.get()[0];
    let panes = if s.explorer.partner().is_some() {
        2.0
    } else {
        1.0
    };
    let _ = passive;
    let pane = ((win - s.sidebar_extent() - s.preview_extent()) / panes - 24.0).max(TILE_W);
    ((pane / TILE_W).floor() as usize).max(1)
}

/// Display indices of the entries (group headings are not shown in the grid).
fn entry_indices(s: &App, passive: bool) -> Vec<usize> {
    let t = tab_for(s, passive);
    (0..t.display_len())
        .filter(|&i| matches!(t.display_row(i), Some(Row::Entry(_))))
        .collect()
}

pub fn grid(s: &App, passive: bool) -> El {
    let cols = columns(s, passive);
    let idx = std::rc::Rc::new(entry_indices(s, passive));
    let rows = idx.len().div_ceil(cols);
    let (i1, i2) = (idx.clone(), idx);
    col()
        .key(pk(s, passive, "tiles"))
        .grow(1.0)
        .min_w(0.0)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            rows,
            TILE_H,
            move |s: &App, r| Cow::Owned(pk(s, passive, &format!("tile-row-{cols}-{r}"))),
            move |s: &App, r| {
                let mut line = row().w_full().px(12.0).h(TILE_H);
                for &d in i1.iter().skip(r * cols).take(cols) {
                    if let Some(Row::Entry(e)) = tab_for(s, passive).display_row(d) {
                        line = line.child(tile(s, e, passive));
                    }
                }
                line
            },
        )
        .virtual_rows_version(i2.len())
}

fn tile(s: &App, e: &trailmix_core::Entry, passive: bool) -> El {
    let k = &s.theme.tokens;
    let t = tab_for(s, passive);
    let selected = t.selection.contains(&e.id);
    let is_dir = e.kind == EntryKind::Dir;
    let category = if is_dir {
        Category::Folder
    } else {
        trailmix_core::kind::category_of_name(&e.name)
    };
    let mut thumb = el().size(THUMB, 72.0).center().radius(6.0);
    let showed_image = category == Category::Image
        && e.size <= MAX_THUMB_SOURCE
        && s.images.as_ref().is_some_and(|cache| {
            let img = cache.file_scaled(&e.path, THUMB, s.ui_scale.get());
            thumb = thumb.clone().pixels_fit(img.pixels(), SurfaceFit::Fill);
            true
        });
    if !showed_image {
        thumb = thumb
            .fill(c(&k.bg_recessed))
            .child(crate::icons::icon(k, category));
    }
    let tile = col()
        .key(pk(s, passive, &format!("row-{:x}", e.id.0)))
        .role("row")
        .label(e.name.clone())
        .w(TILE_W)
        .h(TILE_H - 4.0)
        .py(6.0)
        .gap(4.0)
        .items_center()
        .radius(8.0)
        .fill(if s.drop_over.as_deref() == Some(e.path.as_path()) {
            c(&k.accent).alpha(0.28)
        } else if selected {
            c(&k.row_selected_bg)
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
        .child(thumb)
        .child(
            row()
                .w(TILE_W - 12.0)
                .gap(4.0)
                .items_center()
                .justify_center()
                .children(crate::tags::dot(s, &e.path, 8.0))
                .child(
                    text(e.name.clone())
                        .font(type_::LABEL)
                        .color(c(&k.text_primary))
                        .truncate_middle()
                        .shrink()
                        .min_w(0.0),
                ),
        );
    let tile = entry_events(tile, passive, e.id);
    if is_dir {
        folder_drop_target(tile, e.path.clone())
    } else {
        tile
    }
}
