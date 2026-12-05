//! The optional glass look: soft colour washes behind the window and translucent, blurred
//! panels on top. It is all in-window (`El::backdrop_blur`), so it looks the same on every
//! platform and costs nothing when switched off. With the system's "reduce transparency"
//! preference on, Rune skips the blur and the panels simply draw their (still readable) fill.

use crate::app::App;
use crate::view::c;
use rune::color::{self, Color};
use rune::{El, el};
use trailmix_theme::Tokens;

/// Panel opacity over the wash.
const PANEL_ALPHA: f32 = 0.66;
/// Blur radius behind panels, in points.
const PANEL_BLUR: f32 = 22.0;

/// Fill for a surface: opaque normally, translucent with glass on.
pub fn fill(s: &App, k: &Tokens) -> Color {
    let base = c(&k.surface);
    if s.settings.glass {
        base.alpha(PANEL_ALPHA)
    } else {
        base
    }
}

/// Blur sigma for a surface: none normally.
pub fn blur(s: &App) -> f32 {
    if s.settings.glass { PANEL_BLUR } else { 0.0 }
}

/// The system backdrop a setting value asks for.
pub fn material(name: &str) -> rune::WindowBackdrop {
    match name {
        "mica" => rune::WindowBackdrop::Mica,
        "mica-alt" => rune::WindowBackdrop::MicaAlt,
        "acrylic" => rune::WindowBackdrop::Acrylic,
        "blur" => rune::WindowBackdrop::Blur,
        _ => rune::WindowBackdrop::None,
    }
}

/// The window's own background: the theme colour, or see-through where the system draws a
/// material behind the window. Unfocused windows get the solid colour because Windows replaces
/// the material with a flat grey then.
pub fn root_fill(s: &App, active: rune::WindowBackdrop) -> Color {
    let bg = c(&s.theme.tokens.bg);
    if !active.is_active() || !s.focused {
        return bg;
    }
    match active {
        // Wayland blur is untinted: tint it ourselves.
        rune::WindowBackdrop::Blur => bg.alpha(0.78),
        rune::WindowBackdrop::Acrylic => bg.alpha(0.40),
        _ => Color::TRANSPARENT,
    }
}

/// Large soft blobs of the accent and a complementary hue behind everything, so the blurred
/// panels have something to frost. Empty (and free) with glass off.
pub fn wash(s: &App, window: (f32, f32)) -> Vec<El> {
    if !s.settings.glass {
        return Vec::new();
    }
    let k = &s.theme.tokens;
    let dark = s.theme.dark;
    let a = c(&k.accent);
    let b = color::hex(if dark { "#b06cf0" } else { "#f08c6c" }).unwrap_or(a);
    let strength = if dark { 0.42 } else { 0.30 };
    let blob = |key: &str, at: [f32; 2], tone: Color, r: f32| {
        el().key(key.to_string())
            .absolute(0.0, 0.0)
            .w(window.0)
            .h(window.1)
            .radial_gradient(
                at,
                [window.0 * r, window.1 * r],
                [(0.0, tone.alpha(strength)), (1.0, tone.alpha(0.0))],
            )
    };
    vec![
        blob("glass-wash-a", [0.12, 0.08], a, 0.75),
        blob("glass-wash-b", [0.92, 0.95], b, 0.7),
    ]
}
