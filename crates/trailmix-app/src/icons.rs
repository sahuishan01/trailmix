//! File and folder icons, drawn from plain shapes so they follow the theme and need no assets.

use crate::view::c;
use rune::color::{self, Color};
use rune::{El, col, el, row, text};
use trailmix_core::kind::Category;
use trailmix_theme::Tokens;

pub const ICON_W: f32 = 20.0;
const ICON_H: f32 = 18.0;

fn tint(category: Category, k: &Tokens) -> Color {
    let hex = match category {
        Category::Folder => return c(&k.folder),
        Category::Image => "#2fb67c",
        Category::Video => "#e5604d",
        Category::Audio => "#a86cf0",
        Category::Document => "#5b7cf0",
        Category::Sheet => "#2f9e5b",
        Category::Archive => "#b8895a",
        Category::Code => "#2f9fd8",
        Category::Other => return c(&k.text_secondary),
    };
    color::hex(hex).unwrap_or(Color::TRANSPARENT)
}

fn bar(w: f32, h: f32, fill: Color) -> El {
    el().size(w, h).radius(1.0).fill(fill)
}

pub fn icon(k: &Tokens, category: Category) -> El {
    let tone = tint(category, k);
    if category == Category::Folder {
        // A tab and a body.
        return col()
            .size(ICON_W, ICON_H)
            .justify_end()
            .child(el().size(8.0, 4.0).radius(2.0).fill(tone))
            .child(el().size(ICON_W, 13.0).radius(3.0).fill(tone));
    }
    // A page: tinted body, thin outline, and a mark that hints at the type.
    let mark: El = match category {
        Category::Image => row()
            .gap(2.0)
            .items_center()
            .child(el().size(4.0, 4.0).radius(2.0).fill(tone))
            .child(bar(5.0, 2.0, tone)),
        Category::Audio => row()
            .gap(1.5)
            .items_center()
            .child(bar(2.0, 5.0, tone))
            .child(bar(2.0, 9.0, tone))
            .child(bar(2.0, 6.0, tone)),
        Category::Video => text("▸").color(tone),
        Category::Code => text("{}").color(tone),
        Category::Archive => col()
            .gap(1.5)
            .child(bar(4.0, 2.0, tone))
            .child(bar(4.0, 2.0, tone.alpha(0.5)))
            .child(bar(4.0, 2.0, tone)),
        Category::Sheet => col()
            .gap(2.0)
            .child(
                row()
                    .gap(2.0)
                    .child(bar(4.0, 2.0, tone))
                    .child(bar(4.0, 2.0, tone)),
            )
            .child(
                row()
                    .gap(2.0)
                    .child(bar(4.0, 2.0, tone))
                    .child(bar(4.0, 2.0, tone)),
            ),
        _ => col()
            .gap(2.0)
            .child(bar(8.0, 2.0, tone))
            .child(bar(8.0, 2.0, tone))
            .child(bar(5.0, 2.0, tone)),
    };
    el().size(ICON_W, ICON_H).center().child(
        el().size(14.0, ICON_H)
            .radius(3.0)
            .fill(tone.alpha(0.16))
            .border(1.0, tone.alpha(0.75))
            .center()
            .child(mark),
    )
}

/// Crisp geometric trash-can icon drawn from plain shapes so it matches every theme.
pub fn trash_icon(color: Color) -> El {
    col()
        .size(14.0, 14.0)
        .items_center()
        .justify_center()
        .gap(1.0)
        // Top handle.
        .child(el().size(5.0, 1.5).radius(0.75).fill(color))
        // Lid bar.
        .child(el().size(11.0, 1.5).radius(0.75).fill(color))
        // Bin body with two vertical slits.
        .child(
            row()
                .size(9.0, 8.5)
                .corners([0.5, 0.5, 2.0, 2.0])
                .border(1.2, color)
                .items_center()
                .justify_center()
                .gap(2.0)
                .child(el().size(1.1, 4.5).radius(0.5).fill(color))
                .child(el().size(1.1, 4.5).radius(0.5).fill(color)),
        )
}

/// Crisp geometric push-pin icon drawn from plain shapes so it matches every theme.
pub fn pin_icon(color: Color) -> El {
    col()
        .size(13.0, 13.0)
        .items_center()
        .justify_center()
        // Flat top head.
        .child(el().size(7.0, 2.0).radius(1.0).fill(color))
        // Neck/body.
        .child(
            el().size(4.5, 4.5)
                .corners([0.0, 0.0, 1.0, 1.0])
                .fill(color),
        )
        // Collar.
        .child(el().size(9.0, 1.6).radius(0.8).fill(color))
        // Needle.
        .child(el().size(1.4, 3.5).radius(0.7).fill(color))
}
