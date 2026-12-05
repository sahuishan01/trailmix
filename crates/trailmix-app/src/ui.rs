//! Small shared building blocks of the visual language: all colours come from semantic
//! tokens, never from literals.

use crate::app::App;
use crate::view::c;
use rune::color::Color;
use rune::{Cursor, El, Span, el, rich, row, text};
use trailmix_theme::Tokens;

/// Monospace text (sizes, dates, key caps) in the given colour.
pub fn mono(t: impl Into<String>, color: Color, size: f32) -> El {
    let t: String = t.into();
    let n = t.len();
    rich(t, vec![Span::new(0, n).mono().size(size)])
        .color(color)
        .truncate()
}

/// A 1px horizontal rule.
pub fn hrule(color: Color) -> El {
    el().w_full().h(1.0).fill(color)
}

/// A key-binding badge: monospace on a recessed well with a hairline border.
pub fn keycap(k: &Tokens, label: &str) -> El {
    el().px(7.0)
        .h(22.0)
        .radius(5.0)
        .items_center()
        .fill(c(&k.bg_recessed))
        .border(1.0, c(&k.border_strong))
        .child(mono(label, c(&k.text_secondary), 11.5))
}

/// An uppercase section label.
pub fn section_label(k: &Tokens, label: &str) -> El {
    text(label.to_uppercase())
        .font(rune::tok::type_::SECTION)
        .color(c(&k.text_muted))
}

pub type Pick = Box<dyn Fn(&mut App)>;

/// One choice of a segmented control: element key, label, whether it is the current one,
/// and what picking it does.
pub struct Seg {
    pub key: String,
    pub label: String,
    pub active: bool,
    /// False: shown dimmed and not pressable (the choice does not exist on this system).
    pub enabled: bool,
    pub pick: Pick,
}

impl Seg {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        active: bool,
        pick: impl Fn(&mut App) + 'static,
    ) -> Seg {
        Seg {
            key: key.into(),
            label: label.into(),
            active,
            enabled: true,
            pick: Box::new(pick),
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Seg {
        self.enabled = enabled;
        self
    }
}

/// A compact segmented control: a recessed track with the current choice raised on a pill.
pub fn segmented(k: &Tokens, options: Vec<Seg>) -> El {
    let mut track = row()
        .gap(2.0)
        .padding(3.0)
        .radius(9.0)
        .items_center()
        .fill(c(&k.bg_recessed))
        .border(1.0, c(&k.border_subtle));
    for o in options {
        let pill = el()
            .key(o.key)
            .role("button")
            .label(o.label.clone())
            .h(26.0)
            .px(8.0)
            .radius(6.0)
            .center()
            .child(
                text(o.label)
                    .font(rune::tok::type_::LABEL)
                    .color(if !o.enabled {
                        c(&k.text_muted).alpha(0.6)
                    } else if o.active {
                        c(&k.text_primary)
                    } else {
                        c(&k.text_secondary)
                    }),
            );
        let pill = if o.enabled {
            pill.focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(o.pick)
        } else {
            pill.hit().cursor(Cursor::NotAllowed)
        };
        track = track.child(if o.active {
            pill.fill(c(&k.bg_elevated))
                .border(1.0, c(&k.border_strong))
                .shadow(
                    1.0,
                    4.0,
                    rune::color::hex("#000000")
                        .unwrap_or(Color::TRANSPARENT)
                        .alpha(0.28),
                )
        } else if o.enabled {
            pill.fill(Color::TRANSPARENT).hover_fill(c(&k.row_hover))
        } else {
            pill.fill(Color::TRANSPARENT)
        });
    }
    track
}

/// A "−  value  +" control for a number that moves in steps.
pub fn stepper(k: &Tokens, key: &str, value: String, dec: Pick, inc: Pick) -> El {
    let btn = |id: String, label: &str, f: Pick| {
        el().key(id)
            .role("button")
            .label(label.to_string())
            .size(26.0, 26.0)
            .radius(6.0)
            .center()
            .fill(c(&k.bg_recessed))
            .border(1.0, c(&k.border_subtle))
            .hover_fill(c(&k.row_hover))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(f)
            .child(text(label.to_string()).color(c(&k.text_primary)))
    };
    row()
        .gap(8.0)
        .items_center()
        .child(btn(format!("{key}-dec"), "−", dec))
        .child(
            el().w(52.0)
                .center()
                .child(mono(value, c(&k.text_primary), 12.5)),
        )
        .child(btn(format!("{key}-inc"), "+", inc))
}

/// A labelled form row: fixed-width label on the left, the control after it.
pub fn form_row(k: &Tokens, label: &str, control: El) -> El {
    row()
        .w_full()
        .min_h(36.0)
        .gap(12.0)
        .items_center()
        .child(
            el().w(150.0)
                .child(text(label.to_string()).color(c(&k.text_primary))),
        )
        .child(control)
}

/// Where a movable dialog sits: its centred `base` position plus what the user dragged it by,
/// kept fully inside the window so it can always be grabbed again.
pub fn dialog_origin(
    s: &App,
    id: &'static str,
    base: (f32, f32),
    size: (f32, f32),
    window: (f32, f32),
) -> (f32, f32) {
    let (dx, dy) = s.dialog_offsets.get(id).copied().unwrap_or_default();
    (
        (base.0 + dx).clamp(0.0, (window.0 - size.0).max(0.0)),
        (base.1 + dy).clamp(0.0, (window.1 - size.1).max(0.0)),
    )
}

/// Makes `title` (a dialog's header) a handle that moves the dialog `id` when dragged.
pub fn drag_handle(title: El, id: &'static str) -> El {
    title
        .key(format!("{id}-handle"))
        .cursor(Cursor::Move)
        .on_drag(
            move |s: &mut App, d: &mut rune::Drag, _: &mut rune::Tx| match d.phase {
                rune::Phase::Down => {
                    s.dialog_drag_from = s.dialog_offsets.get(id).copied().unwrap_or_default();
                }
                rune::Phase::Move | rune::Phase::Up => {
                    let (ox, oy) = s.dialog_drag_from;
                    s.dialog_offsets.insert(id, (ox + d.dx, oy + d.dy));
                }
            },
        )
}
