//! Trailmix: the Rune app.

#![forbid(unsafe_code)]

mod app;
mod view;

use app::{App, config_path, home_dir};
use rune::{AppSpec, Key, KeyEvent, Tx};
use trailmix_explorer::{Command, Select};
use trailmix_settings::Settings;

fn init() -> App {
    let settings = Settings::load(&config_path()).settings();
    App::new(home_dir(), settings)
}

fn poll(s: &mut App, _now: f64, _tx: &mut Tx) -> bool {
    s.drain()
}

fn on_key(s: &mut App, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    // The address bar owns the keyboard while it is being edited.
    if s.editing_address {
        return false;
    }
    let m = ev.mods;
    let cmd = match &ev.key {
        Key::Down => Command::Select(Select::Move { delta: 1, extend: m.shift }),
        Key::Up => Command::Select(Select::Move { delta: -1, extend: m.shift }),
        Key::PageDown => Command::Select(Select::Move { delta: 15, extend: m.shift }),
        Key::PageUp => Command::Select(Select::Move { delta: -15, extend: m.shift }),
        Key::Home => Command::Select(Select::Move { delta: i32::MIN / 2, extend: m.shift }),
        Key::End => Command::Select(Select::Move { delta: i32::MAX / 2, extend: m.shift }),
        Key::Enter => Command::OpenFocused,
        Key::Backspace => Command::Up,
        Key::Left if m.alt => Command::Back,
        Key::Right if m.alt => Command::Forward,
        _ if ev.is_command('a') => Command::Select(Select::All),
        _ if ev.is_command('t') => Command::NewTab,
        _ if ev.is_command('w') => Command::CloseTab,
        _ if ev.is_command('r') => Command::Refresh,
        _ if ev.is_command('h') => Command::ToggleHidden,
        _ if ev.is_command('l') => {
            s.begin_address_edit();
            return true;
        }
        Key::Tab if m.ctrl => {
            if m.shift { Command::PrevTab } else { Command::NextTab }
        }
        _ => return false,
    };
    s.dispatch(cmd);
    true
}

fn main() {
    rune::run(AppSpec::<App> {
        poll: Some(poll),
        on_key: Some(on_key),
        setup: Some(|s, waker| s.attach(waker)),
        scenes: &[
            ("demo", |s| {
                s.theme = trailmix_theme::Theme::dark();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(&d.join("src")))));
            }),
            ("demo-light", |s| {
                s.theme = trailmix_theme::Theme::light();
                s.show_sync(app::demo_dir());
            }),
        ],
        ..AppSpec::new("Trailmix", (1000.0, 640.0), init, view::view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use trailmix_settings::Settings;

    fn runtime(path: std::path::PathBuf) -> Runtime<App> {
        let mut app = App::new(path.clone(), Settings::default());
        app.show_sync(path);
        let mut rt = Runtime::new(app, view::view, (1000.0, 640.0), Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<App>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element `{key}`"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    /// Waits for the worker thread's listing to arrive, as the real poll loop would.
    fn settle(rt: &mut Runtime<App>) {
        for _ in 0..200 {
            rt.state.drain();
            if !rt.state.explorer.active().loading {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // State changed outside a handler, so ask for the view to be rebuilt.
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn clicking_a_breadcrumb_goes_to_that_folder() {
        let d = app::demo_dir();
        let mut rt = runtime(d.clone());
        // Crumbs are numbered from the root; the last one is the current folder.
        let n = d.components().count();
        click(&mut rt, &format!("crumb-{}", n - 2));
        settle(&mut rt);
        assert_eq!(rt.state.explorer.active().path(), d.parent().unwrap());
        assert!(rt.state.explorer.active().visible().any(|e| e.name == "Projects"));
    }

    #[test]
    fn double_clicking_a_folder_enters_it_and_back_returns() {
        let d = app::demo_dir();
        let mut rt = runtime(d.clone());
        let src = trailmix_core::EntryId::of(&d.join("src"));
        let key = format!("{:x}", src.0);
        let (x, y) = rt.find(&key).expect("src row is on screen");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        settle(&mut rt);
        assert_eq!(rt.state.explorer.active().path(), d.join("src"));
        click(&mut rt, "back");
        settle(&mut rt);
        assert_eq!(rt.state.explorer.active().path(), d);
    }

    #[test]
    fn clicking_a_column_header_sorts_and_clicking_again_reverses() {
        let mut rt = runtime(app::demo_dir());
        click(&mut rt, "sort-size");
        click(&mut rt, "sort-size");
        let first_file = rt.state.explorer.active().visible().find(|e| e.kind == trailmix_core::EntryKind::File).unwrap().name.clone();
        assert_eq!(first_file, "holiday.mp4", "biggest file first when descending");
    }

    #[test]
    fn a_missing_folder_shows_an_error_not_a_crash() {
        let mut rt = runtime(app::demo_dir());
        rt.state.dispatch(Command::Navigate("/definitely/not/here".into()));
        rt.invalidate();
        settle(&mut rt);
        assert!(rt.state.explorer.active().error.is_some());
        click(&mut rt, "back");
        settle(&mut rt);
        assert!(rt.state.explorer.active().error.is_none());
    }
}
