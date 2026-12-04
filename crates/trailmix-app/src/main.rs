//! Trailmix, milestone 1: an empty window that follows the active theme and remembers it.

#![forbid(unsafe_code)]

use rune::color::{self, Color};
use rune::tok::type_;
use rune::{AppSpec, Cx, El, col, el, text};
use std::path::PathBuf;
use trailmix_settings::Settings;
use trailmix_theme::{Hex, Theme};

struct State {
    settings: Settings,
    theme: Theme,
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("trailmix").join("settings.toml")
}

fn resolve_theme(id: &str) -> Theme {
    Theme::find_builtin(id).unwrap_or_else(Theme::dark)
}

fn init() -> State {
    let settings = Settings::load(&config_path()).settings();
    let theme = resolve_theme(&settings.theme);
    State { settings, theme }
}

fn c(h: &Hex) -> Color {
    color::hex(&h.0).unwrap_or(Color::TRANSPARENT)
}

fn toggle_theme(s: &mut State) {
    let next = if s.theme.dark { Theme::light() } else { Theme::dark() };
    s.settings.theme = next.id.clone();
    s.theme = next;
    // Failing to persist must never break the UI.
    let _ = s.settings.save(&config_path());
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let k = &s.theme.tokens;
    let title = text("Trailmix").font(type_::TITLE).color(c(&k.text));
    let sub = text(format!("Theme: {}", s.theme.name)).color(c(&k.text_muted));
    let button = el()
        .key("theme-toggle")
        .role("button")
        .label("Switch theme")
        .focusable(true)
        .size(160.0, 36.0)
        .radius(8.0)
        .fill(c(&k.accent))
        .center()
        .on_press(toggle_theme)
        .child(text("Switch theme").color(c(&k.accent_text)));
    col().w_full().h_full().center().gap(14.0).fill(c(&k.bg)).child(title).child(sub).child(button)
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[("light", |s| {
            s.theme = Theme::light();
        })],
        ..AppSpec::new("Trailmix", (640.0, 400.0), init, view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn pressing_the_button_switches_the_theme() {
        let env = Env { system_dark: true, scale: 1.0 };
        let state = State { settings: Settings::default(), theme: Theme::dark() };
        let mut rt = Runtime::new(state, view, (640.0, 400.0), env);
        rt.frame(0.0);
        let (x, y) = rt.find("theme-toggle").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.theme.id, "trailmix-light");
    }
}
