//! The optional glass look: soft colour washes behind the window and translucent, blurred
//! panels on top. It is all in-window (`El::backdrop_blur`), so it looks the same on every
//! platform and costs nothing when switched off. With the system's "reduce transparency"
//! preference on, Rune skips the blur and the panels simply draw their (still readable) fill.

use crate::app::App;
use crate::view::c;
use rune::color::Color;
use rune::{El, el};
use trailmix_theme::Hex;

/// Blur radius behind panels, in points.
const PANEL_BLUR: f32 = 22.0;

/// What a surface is, which decides how see-through it gets with glass on.
#[derive(Clone, Copy)]
pub enum Surface {
    Sidebar,
    /// Tab bar, toolbar, status bar, preview pane.
    Chrome,
    /// The file list.
    Content,
    /// Menus and dialogs.
    Elevated,
}

/// Whether surfaces let the window behind them show: with Glass on, and also whenever a window
/// material is chosen (an opaque panel would hide it, leaving it visible only at the borders).
pub fn see_through(s: &App) -> bool {
    s.settings.glass || !matches!(s.material_plan(), trailmix_material::Resolved::Plain)
}

/// Fill for a surface: its solid theme colour normally, translucent with glass on.
pub fn fill(s: &App, token: &Hex, surface: Surface) -> Color {
    let base = c(token);
    if !see_through(s) {
        return base;
    }
    let k = &s.theme.tokens;
    // Menus and dialogs float over text. Without a blur of their own to frost what is under
    // them (the system's blur only covers the window's back), they must stay nearly solid.
    if matches!(surface, Surface::Elevated) && blur(s) == 0.0 {
        return base.alpha(0.96);
    }
    let pct = match surface {
        Surface::Sidebar => k.glass_sidebar_alpha,
        Surface::Chrome => k.glass_chrome_alpha,
        Surface::Content => k.glass_content_alpha,
        Surface::Elevated => k.glass_elevated_alpha,
    };
    // With a real window material behind, go further: the material should be seen, not hinted.
    let reach = f32::from(s.settings.surface_opacity.clamp(20, 100)) / 100.0;
    base.alpha(f32::from(pct) / 100.0 * reach)
}

/// Blur sigma for a surface: none normally.
pub fn blur(s: &App) -> f32 {
    // With a window material the blur is the system's, of the apps behind the window. Blurring
    // inside the window as well would sample our own (transparent) frame and hide that.
    let own = matches!(s.material_plan(), trailmix_material::Resolved::Plain);
    if s.settings.glass && own {
        PANEL_BLUR
    } else {
        0.0
    }
}

/// Dims the window behind a dialog.
pub fn scrim_color(s: &App) -> Color {
    let black = rune::color::hex("#000000").unwrap_or(Color::TRANSPARENT);
    black.alpha(if s.theme.dark { 0.28 } else { 0.14 })
}

/// Gives a floating panel (`radius` is its corner radius, `width` its width) its edge: an
/// outline all round, a bright line along the top inner edge and a wide soft shadow. The
/// outline and the shadow stay (in the plain theme colours) with glass off; the specular
/// line is glass only.
pub fn float(s: &App, panel: El, radius: f32, width: f32) -> El {
    let k = &s.theme.tokens;
    let dark = s.theme.dark;
    let black = rune::color::hex("#000000").unwrap_or(Color::TRANSPARENT);
    let panel = panel
        .border(
            1.0,
            if s.settings.glass {
                c(&k.glass_border_outer)
            } else {
                c(&k.border_strong)
            },
        )
        .shadow(18.0, 48.0, black.alpha(if dark { 0.45 } else { 0.18 }))
        .shadow(2.0, 8.0, black.alpha(if dark { 0.30 } else { 0.10 }));
    if !s.settings.glass {
        return panel;
    }
    panel.child(
        el().key("glass-specular")
            .absolute(radius, 0.0)
            .w((width - 2.0 * radius).max(0.0))
            .h(1.0)
            .fill(c(&k.glass_specular_top)),
    )
}

/// The Rune backdrop for a material the windowing layer draws.
pub fn material_of(kind: trailmix_material::Kind) -> rune::WindowBackdrop {
    use trailmix_material::Kind;
    match kind {
        Kind::Mica => rune::WindowBackdrop::Mica,
        Kind::MicaAlt => rune::WindowBackdrop::MicaAlt,
        Kind::Acrylic => rune::WindowBackdrop::Acrylic,
        Kind::Blur => rune::WindowBackdrop::Blur,
        Kind::None => rune::WindowBackdrop::None,
    }
}

/// The window's own background: the theme colour, or see-through where the system draws a
/// material behind the window. Unfocused windows get the solid colour because Windows replaces
/// the material with a flat grey then.
pub fn root_fill(s: &App, active: rune::WindowBackdrop) -> Color {
    let bg = c(&s.theme.tokens.bg_primary);
    // Windows' own blur/acrylic sits behind a fully clear window; it does not grey out when the
    // window loses focus the way Mica does.
    if s.accent_on {
        return Color::TRANSPARENT;
    }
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

/// The scene the in-window glass frosts, for machines with no system blur to use: several large
/// colour fields in different hues, so every panel (sidebar, bars, list) blurs something
/// different. Empty (and free) with glass off, and when the system draws the material instead.
pub fn wash(s: &App, window: (f32, f32), backdrop: rune::WindowBackdrop) -> Vec<El> {
    if !s.settings.glass || backdrop.is_active() || s.accent_on {
        return Vec::new();
    }
    let k = &s.theme.tokens;
    let accent = c(&k.accent);
    let hue = |hex: &str| rune::color::hex(hex).unwrap_or(accent);
    let strength = if s.theme.dark { 0.42 } else { 0.30 };
    let blob = |key: &str, at: [f32; 2], tone: Color, r: [f32; 2]| {
        el().key(key.to_string())
            .absolute(0.0, 0.0)
            .w(window.0)
            .h(window.1)
            .radial_gradient(
                at,
                [window.0 * r[0], window.1 * r[1]],
                [(0.0, tone.alpha(strength)), (1.0, tone.alpha(0.0))],
            )
    };
    vec![
        blob("glass-wash-a", [0.08, 0.10], accent, [0.55, 0.8]),
        blob("glass-wash-b", [0.92, 0.18], hue("#a855f7"), [0.5, 0.7]),
        blob("glass-wash-c", [0.30, 0.95], hue("#06b6d4"), [0.6, 0.7]),
        blob("glass-wash-d", [0.88, 0.92], hue("#f97316"), [0.45, 0.6]),
    ]
}
