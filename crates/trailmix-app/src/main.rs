// Release builds on Windows are a GUI program: no console window behind the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Trailmix: the Rune app.

#![forbid(unsafe_code)]

mod app;
mod archive;
mod bulk;
mod commands;
mod connect;
mod diskanalyzer;
mod dupes;
mod find;
mod folder_view;
mod foldersize;
mod glass;
mod grid;
mod icons;
mod jobs;
mod overlays;
mod pdf;
mod plugininstall;
mod plugins;
mod preview;
mod sidebar;
mod tags;
mod themeedit;
mod typeahead;
mod ui;
mod update;
mod view;
mod whatsnew;
mod workspaces;

use app::{App, config_path, home_dir};
use rune::{AppSpec, Key, KeyEvent, Tx};
use trailmix_explorer::{Command, Select};
use trailmix_settings::Settings;

/// The path given on the command line, if any (`trailmix <path>`).
fn cli_path() -> Option<std::path::PathBuf> {
    std::env::args_os()
        .skip(1)
        .find(|a| !a.to_string_lossy().starts_with('-'))
        .map(std::path::PathBuf::from)
}

/// Prints `[startup] +<ms>ms <label>` to stderr when `TRAILMIX_TRACE_STARTUP=1`.
pub(crate) fn trace_startup(label: &str) {
    static START: std::sync::OnceLock<Option<std::time::Instant>> = std::sync::OnceLock::new();
    let start = START.get_or_init(|| {
        (std::env::var_os("TRAILMIX_TRACE_STARTUP").as_deref() == Some("1".as_ref()))
            .then(std::time::Instant::now)
    });
    if let Some(t0) = start {
        eprintln!("[startup] +{}ms {label}", t0.elapsed().as_millis());
    }
}

type StartupArgs = (
    Settings,
    trailmix_material::Os,
    trailmix_settings::session::Session,
    bool,
);

static STARTUP_ARGS: std::sync::OnceLock<std::sync::Mutex<Option<StartupArgs>>> =
    std::sync::OnceLock::new();

fn init() -> App {
    let (settings, os, session, start_hidden) = STARTUP_ARGS
        .get()
        .and_then(|m| m.lock().ok().and_then(|mut g| g.take()))
        .unwrap_or_else(|| {
            (
                Settings::load(&config_path()).settings(),
                trailmix_material::Os::detect(),
                trailmix_settings::session::Session::load(&app::session_path()),
                false,
            )
        });
    let cli = cli_path();
    // With a path on the command line that folder is shown; otherwise the last tabs return (when enabled).
    let first_alive = session.tabs.iter().find(|p| p.is_dir()).cloned();
    let restored = cli.is_none()
        && settings.restore_session
        && (first_alive.is_some() || (settings.web_persist_tabs && !session.web_tabs.is_empty()));
    let start = cli
        .filter(|_| !restored)
        .and_then(|p| std::fs::canonicalize(p).ok())
        .map(|p| trailmix_core::places::plain(&p))
        .map(|p| {
            if p.is_dir() {
                p
            } else {
                p.parent().map(Into::into).unwrap_or_else(home_dir)
            }
        })
        .unwrap_or_else(home_dir);
    let start = if restored {
        first_alive.unwrap_or(start)
    } else {
        start
    };
    let mut app = App::with_os(start, settings, os);
    app.started_hidden = start_hidden;
    app.split_ratio = session.split_ratio;
    app.recents = session.recents.clone();
    app.recents.truncate(app.settings.recents_limit.min(50));
    if restored {
        app.restore_session(&session);
    }
    app.refresh_material();
    app.folder_views = trailmix_settings::views::FolderViews::load(
        &app.config_path.with_file_name("folder_views.toml"),
    );
    app.load_tags();
    app.load_workspaces();
    if trailmix_theme::Theme::find_builtin(&app.settings.theme).is_none() {
        app.load_custom_themes();
    }
    app.maybe_show_whats_new();
    app.sync_views();
    trace_startup("init_done");
    app
}

fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    if s.want_quit {
        tx.quit();
        return false;
    }
    let mut changed = false;
    if s.in_background {
        let _ = s.drain();
        if s.want_quit {
            tx.quit();
            return false;
        }
        if s.in_background {
            return false;
        }
        // Woke out of background during `drain()` (e.g. `tm <path>`): run the full poll now.
        changed = true;
    }
    s.save_session(now);
    s.sync_views();
    s.sync_folder_sizes();
    s.tick_drive_space();
    s.tick_update_check(now);
    // Windows may ignore the material asked for while the window is still opening (it then
    // only appears after a drag), so ask again a few times in the first moments.
    s.startup_polls = s.startup_polls.saturating_add(1);
    if s.startup_polls == 2 {
        if trailmix_theme::Theme::find_builtin(&s.settings.theme).is_some() {
            s.load_custom_themes();
        }
        std::thread::spawn(archive::sweep);
        if s.settings.check_updates {
            s.check_for_updates(false);
        }
        // Shed cold one-time init pages (GPU/driver/fonts/plugin init) once startup settles.
        s.startup_trim_at = Some(now + 3.0);
    }
    if let Some(at) = s.startup_trim_at {
        if now >= at {
            s.startup_trim_at = None;
            #[cfg(not(test))]
            trailmix_material::trim_working_set();
            if s.settings.perf_overlay {
                s.perf_last_at = 0.0;
            }
        } else {
            tx.wake_at(at);
        }
    }
    if matches!(s.startup_polls, 3 | 12 | 40 | 120) && s.accent_on {
        trailmix_material::reapply();
        changed = true;
    }
    if let Some(b) = s.pending_backdrop.take() {
        tx.set_window_backdrop(b);
        changed = true;
    }
    changed |=
        s.sync_theme_editor() | s.drain() | s.sync_overlays() | s.scroll_moved() | s.sync_preview();
    changed |= s.sync_webview() | s.tick_perf(now);
    s.sync_columns();
    // Focus a control that was just opened, once the view has built it.
    if let Some((key, tries)) = s.want_focus.clone() {
        if tx.focused() == Some(key.as_str()) || tries >= 5 {
            s.want_focus = None;
        } else {
            if key == "wv-url" {
                trailmix_webview::focus_owner();
            }
            tx.focus(key.clone(), false);
            if key == "rename-edit" || key == "wv-url" {
                tx.select_all_text(key.clone());
            }
            s.want_focus = Some((key, tries + 1));
            changed = true;
        }
    }
    if let Some((key, y)) = s.take_pending_scroll() {
        tx.scroll_to_y(key, y);
        changed = true;
    }
    if let Some(m) = &s.menu {
        let elapsed = m.opened_at.elapsed().as_secs_f32();
        let overflows: Vec<(String, f32)> = m
            .label_scroll
            .borrow()
            .iter()
            .filter(|(_, max_x)| **max_x > 1.0)
            .map(|(k, max_x)| (k.clone(), *max_x))
            .collect();
        for (key, max_x) in overflows {
            tx.scroll_to_x(key, menu_marquee_offset(elapsed, max_x));
            changed = true;
        }
    }
    // Copy as path: the clipboard is only reachable from a handler or poll, which has a `Tx`.
    match s.take_clipboard() {
        Some(text) => {
            tx.copy(text);
            true
        }
        None => changed,
    }
}

/// Smooth ping-pong marquee offset: pause at start, scroll at 36 px/s, pause at end, scroll back.
fn menu_marquee_offset(elapsed: f32, max_x: f32) -> f32 {
    const SPEED: f32 = 36.0;
    const PAUSE: f32 = 0.9;
    let travel = (max_x / SPEED).max(0.1);
    let cycle = 2.0 * (PAUSE + travel);
    let t = elapsed.rem_euclid(cycle);
    if t < PAUSE {
        0.0
    } else if t < PAUSE + travel {
        (t - PAUSE) * SPEED
    } else if t < 2.0 * PAUSE + travel {
        max_x
    } else {
        max_x - (t - (2.0 * PAUSE + travel)) * SPEED
    }
}

fn on_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let handled = handle_key(s, ev);
    if let Some((key, y)) = s.take_pending_scroll() {
        tx.scroll_to_y(key, y);
        return true;
    }
    handled
}

/// All keyboard handling; separate from `on_key` so tests can drive it without a `Tx`.
fn handle_key(s: &mut App, ev: &KeyEvent) -> bool {
    // The address bar owns the keyboard while it is being edited.
    if s.menu.is_some() {
        // An open menu owns the keyboard: Escape closes it, nothing leaks through to the list.
        match ev.key {
            Key::Escape => s.close_menu(),
            Key::Down => s.menu_move(1),
            Key::Up => s.menu_move(-1),
            Key::Enter => s.menu_activate(),
            _ => {}
        }
        return true;
    }
    if s.search.is_some() && ev.key == Key::Escape {
        s.close_search();
        return true;
    }
    if s.whats_new.is_some() && ev.key == Key::Escape {
        s.close_whats_new();
        return true;
    }
    if s.dupes.is_some() && ev.key == Key::Escape {
        s.close_dupes();
        return true;
    }
    if s.quick_look {
        // Space (or Escape) closes the look; the arrows still move through the list.
        let space = matches!(&ev.key, Key::Text(t) if t == " ");
        if ev.key == Key::Escape || space {
            s.quick_look = false;
            return true;
        }
    }
    if s.props.is_some() && ev.key == Key::Escape {
        s.close_properties();
        return true;
    }
    // Settings: while a shortcut is being recorded, the next chord is the answer.
    if s.record_key(ev) {
        return true;
    }
    // The palette, settings, and modal dialogs own the keyboard: never leak Delete/Enter/arrows
    // through to the hidden file list behind them.
    if s.overlays.palette.is_some()
        || s.overlays.settings.is_some()
        || s.overlays.bulk.is_some()
        || s.overlays.theme_editor.is_some()
        || s.plugin_install.is_some()
        || s.dupes.is_some()
        || s.props.is_some()
        || s.whats_new.is_some()
    {
        return false;
    }
    if s.webview_visible {
        if (ev.mods.ctrl || ev.mods.cmd)
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("l"))
        {
            trailmix_webview::focus_owner();
            s.want_focus = Some(("wv-url".into(), 0));
            return true;
        }
        return false;
    }
    // Non-Files panes (Disk Analyzer, Plugin UI, Web) do not forward file-list keys to Explorer.
    if s.active_pane != app::ActivePane::Files {
        return false;
    }
    if s.editing_address || s.explorer.active().renaming.is_some() {
        return false;
    }
    let m = ev.mods;
    // Moving through the list is fixed (not rebindable) and only applies to unmodified arrows.
    if !m.alt && !m.ctrl && !m.cmd {
        let grid = s.grid_for(s.explorer.active().path());
        let cols = grid::columns(s, false) as i32;
        let delta = match ev.key {
            Key::Down => Some(if grid { cols } else { 1 }),
            Key::Up => Some(if grid { -cols } else { -1 }),
            Key::Right if grid => Some(1),
            Key::Left if grid => Some(-1),
            Key::PageDown => Some(15),
            Key::PageUp => Some(-15),
            Key::Home => Some(i32::MIN / 2),
            Key::End => Some(i32::MAX / 2),
            _ => None,
        };
        if let Some(delta) = delta {
            s.dispatch(Command::Select(Select::Move {
                delta,
                extend: m.shift,
            }));
            return true;
        }
    }
    // Space looks at the selected item, unless it is the start of a name being typed.
    if matches!(&ev.key, Key::Text(t) if t == " ")
        && !m.alt
        && !m.ctrl
        && !m.cmd
        && !s.type_ahead_active()
        && s.search.is_none()
        && s.address_focus_free()
        && matches!(s.explorer.active().selected_paths().as_slice(), [_])
    {
        s.toggle_quick_look();
        return true;
    }
    // Typing a name jumps to the first file that starts with it.
    if let Key::Text(t) = &ev.key
        && !m.alt
        && !m.ctrl
        && !m.cmd
        && s.search.is_none()
        && s.address_focus_free()
        && s.type_ahead(t)
    {
        return true;
    }
    let Some(chord) = commands::chord_of(ev) else {
        return false;
    };
    match s.keymap.lookup(&chord).map(str::to_string) {
        Some(id) => {
            // A plugin command learns which shortcut started it, and may decline the key.
            s.plugin_trigger = (
                trailmix_plugin::Via::Shortcut,
                Some(chord.display(commands::is_mac())),
            );
            let handled = s.run_command(&id);
            s.plugin_trigger = Default::default();
            handled
        }
        None => false,
    }
}

fn main() {
    trace_startup("main");
    // Already running? Hand the path over, or just raise the window when launched with no args.
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let new_window = args.iter().any(|a| a == "--new-window");
    let start_hidden = args.iter().any(|a| a == "--background");
    if !new_window && !start_hidden {
        let cfg = config_path();
        if let Some(dir) = cfg.parent() {
            if let Some(path) = cli_path() {
                let path =
                    trailmix_core::places::plain(&std::fs::canonicalize(&path).unwrap_or(path));
                if trailmix_instance::send(dir, &path).is_ok() {
                    return;
                }
            } else if args.is_empty() && trailmix_instance::focus(dir).is_ok() {
                return;
            }
        }
    }
    let settings = Settings::load(&config_path()).settings();
    let session = trailmix_settings::session::Session::load(&app::session_path());
    let win = (session.window[0], session.window[1]);
    let os = trailmix_material::Os::detect();
    // What Rune draws itself (a DWM backdrop on Windows 11, compositor blur on Wayland);
    // Windows' accent blur is applied by `App::refresh_material` once the window exists.
    let material = match trailmix_material::resolve(
        os,
        trailmix_material::Kind::parse(&settings.window_material),
    ) {
        trailmix_material::Resolved::Native(kind) => glass::material_of(kind),
        _ => rune::WindowBackdrop::None,
    };
    let _ = STARTUP_ARGS.set(std::sync::Mutex::new(Some((
        settings,
        os,
        session,
        start_hidden,
    ))));
    let mut app = rune::App::new(AppSpec::<App> {
        poll: Some(poll),
        on_key: Some(on_key),
        setup: Some(|s, waker| s.attach(waker)),
        scenes: &[
            ("demo", |s| {
                s.theme = trailmix_theme::Theme::dark();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                    &d.join("src"),
                ))));
            }),
            ("ops", |s| {
                s.theme = trailmix_theme::Theme::dark();
                s.show_sync(app::demo_dir());
                s.show_demo_job();
            }),
            ("menu", |s| {
                s.theme = trailmix_theme::Theme::dark();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.open_menu(
                    420.0,
                    260.0,
                    trailmix_explorer::menu::Target::Entry(trailmix_core::EntryId::of(
                        &d.join("report-2024.pdf"),
                    )),
                );
                if let Some(m) = s.menu.as_mut() {
                    m.apps = vec![
                        trailmix_open::AppEntry {
                            id: "viewer.desktop".into(),
                            name: "Document Viewer".into(),
                        },
                        trailmix_open::AppEntry {
                            id: "browser.desktop".into(),
                            name: "Web Browser".into(),
                        },
                    ];
                    m.sub_open = true;
                }
            }),
            ("props", |s| {
                s.theme = trailmix_theme::Theme::dark();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                    &d.join("src"),
                ))));
                s.dispatch(Command::Properties);
                // Properties are computed on a worker thread; let them land before the snapshot.
                for _ in 0..200 {
                    s.drain();
                    if s.props.as_ref().is_some_and(|p| p.details.done) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }),
            ("palette", |s| {
                s.theme = trailmix_theme::Theme::dark();
                s.show_sync(app::demo_dir());
                s.open_palette();
                if let Some(p) = s.overlays.palette.as_mut() {
                    p.query = rune::TextEdit::new("cop");
                }
                s.palette_refresh();
            }),
            ("settings", |s| {
                s.theme = trailmix_theme::Theme::dark();
                s.show_sync(app::demo_dir());
                s.open_settings();
                s.start_recording("file.paste");
            }),
            ("search", |s| {
                s.theme = trailmix_theme::Theme::dark();
                let d = app::demo_dir();
                std::fs::create_dir_all(d.join("notes/old")).ok();
                std::fs::write(d.join("notes/old/report-draft.txt"), "x").ok();
                std::fs::write(d.join("photos/report-cover.png"), "x").ok();
                s.show_sync(d);
                s.begin_search();
                if let Some(f) = s.search.as_mut() {
                    f.query = rune::TextEdit::new("report");
                    f.deep = true;
                }
                s.sync_search();
                for _ in 0..200 {
                    s.drain();
                    if s.search.as_ref().is_some_and(|f| f.end.is_some()) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }),
            ("grouped", |s| {
                s.theme = trailmix_theme::Theme::midnight();
                s.show_sync(app::demo_dir());
                s.run_command("view.group_kind");
            }),
            ("split", |s| {
                s.theme = trailmix_theme::Theme::midnight();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.run_command("view.split");
                s.dispatch(Command::Navigate(d.join("src")));
            }),
            ("bulk", |s| {
                s.theme = trailmix_theme::Theme::midnight();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                for n in ["README.md", "Cargo.toml", "budget.xlsx", "todo.txt"] {
                    s.dispatch(Command::Select(Select::Toggle(trailmix_core::EntryId::of(
                        &d.join(n),
                    ))));
                }
                s.open_bulk_rename();
                if let Some(ui) = s.overlays.bulk.as_mut() {
                    ui.prefix = rune::TextEdit::new("2024-");
                    ui.rules.case = trailmix_core::bulk::CaseMode::Lower;
                    ui.rules.number = trailmix_core::bulk::NumberAt::End;
                    ui.rules.digits = 2;
                }
                s.sync_bulk();
                if let Some(ui) = s.overlays.bulk.as_mut() {
                    ui.rules.case = trailmix_core::bulk::CaseMode::Lower;
                    ui.rules.number = trailmix_core::bulk::NumberAt::End;
                    ui.rules.digits = 2;
                }
                s.bulk_set(|_| {});
            }),
            ("demo-sand", |s| {
                s.theme = trailmix_theme::Theme::sand();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                    &d.join("src"),
                ))));
            }),
            ("address-light", |s| {
                s.theme = trailmix_theme::Theme::light();
                s.show_sync(app::demo_dir());
                s.begin_address_edit();
            }),
            ("preview", |s| {
                s.theme = trailmix_theme::Theme::dark();
                s.settings.show_preview = true;
                s.settings.favorites = vec![app::demo_dir().join("src")];
                s.refresh_places();
                for _ in 0..100 {
                    s.drain();
                    if !s.drive_space.is_empty() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                    &d.join("notes"),
                ))));
                s.sync_preview();
                for _ in 0..300 {
                    s.drain();
                    if s.preview.as_ref().is_some_and(|p| p.content.is_some()) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }),
            ("glass", |s| {
                s.theme = trailmix_theme::Theme::aurora_night();
                s.settings.glass = true;
                s.settings.show_preview = true;
                s.refresh_places();
                let d = app::demo_dir();
                s.show_sync(d.clone());
                s.dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                    &d.join("notes"),
                ))));
                s.open_menu(
                    560.0,
                    300.0,
                    trailmix_explorer::menu::Target::Entry(trailmix_core::EntryId::of(
                        &d.join("README.md"),
                    )),
                );
                s.sync_preview();
                for _ in 0..200 {
                    s.drain();
                    if !s.drive_space.is_empty() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }),
            ("aurora-day", |s| {
                s.theme = trailmix_theme::Theme::aurora_day();
                s.settings.glass = true;
                s.show_sync(app::demo_dir());
                s.open_settings();
            }),
            ("demo-light", |s| {
                s.theme = trailmix_theme::Theme::light();
                s.show_sync(app::demo_dir());
            }),
        ],
        ..AppSpec::new("Trailmix", win, init, view::view)
    });
    app = app.on_focus(|s, focused, _| s.focused = focused);
    // A material shows through a transparent window, and the setting changes live, so the
    // window is transparent from the start wherever any material can exist. Our root fill is
    // opaque unless a material is really active, so a plain window looks the same.
    if cfg!(any(windows, target_os = "linux")) {
        app = app.window_options(rune::WindowOptions {
            transparent: true,
            ..Default::default()
        });
    }
    if material.is_active() {
        app = app.window_backdrop(material);
    }
    // The tab bar is the title bar: the system's window buttons (Windows) or traffic lights
    // (macOS) are drawn over it, and `Cx::chrome_insets` keeps our buttons clear of them. Where
    // the desktop draws the frame itself (X11, KDE) nothing changes.
    app = app.titlebar(rune::Titlebar::new(view::TAB_H));
    // Windows 10 blur and acrylic are applied to the native window: hook it up as it appears.
    app = app.on_window(|w| {
        use rune::raw_window_handle::RawWindowHandle;
        let hwnd = w
            .with_raw_handle(|h| match h.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                _ => None,
            })
            .ok()
            .flatten();
        if let Some(hwnd) = hwnd {
            trailmix_material::attach(hwnd);
            trailmix_webview::set_owner_hwnd(hwnd as usize);
        }
    });
    // So `tm <path>`, `Ctrl+Alt+E`, and the tray icon can reopen/raise this window.
    let handle = app.handle();
    app::set_raise(move || handle.open());
    let mut app = app.keep_running();
    if start_hidden {
        app = app.windowless();
    }
    let app = app.on_close_request(|s: &mut App, tx: &mut Tx| {
        if s.settings.keep_in_background && !s.want_quit {
            s.enter_background();
            rune::CloseResponse::Close
        } else {
            tx.quit();
            rune::CloseResponse::Close
        }
    });
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use trailmix_settings::Settings;

    fn runtime(path: std::path::PathBuf) -> Runtime<App> {
        let mut app = App::new(path.clone(), Settings::default());
        app.show_sync(path);
        let mut rt = Runtime::new(
            app,
            view::view,
            (1000.0, 640.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<App>, key: &str) {
        // Layout animates: let a freshly shown element reach its place before aiming at it.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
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
        assert!(
            rt.state
                .explorer
                .active()
                .visible()
                .any(|e| e.name == "Projects")
        );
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
        let first_file = rt
            .state
            .explorer
            .active()
            .visible()
            .find(|e| e.kind == trailmix_core::EntryKind::File)
            .unwrap()
            .name
            .clone();
        assert_eq!(
            first_file, "holiday.mp4",
            "biggest file first when descending"
        );
    }

    #[test]
    fn a_missing_folder_shows_an_error_not_a_crash() {
        let mut rt = runtime(app::demo_dir());
        rt.state
            .dispatch(Command::Navigate("/definitely/not/here".into()));
        rt.invalidate();
        settle(&mut rt);
        assert!(rt.state.explorer.active().error.is_some());
        click(&mut rt, "back");
        settle(&mut rt);
        assert!(rt.state.explorer.active().error.is_none());
    }

    /// A trash that holds items in a folder, safe to share with worker threads.
    struct TestTrash {
        dir: std::path::PathBuf,
        items: std::sync::Mutex<Vec<(std::path::PathBuf, std::path::PathBuf)>>,
    }
    impl trailmix_core::ops::TrashBackend for TestTrash {
        fn trash(&self, p: &std::path::Path) -> std::io::Result<()> {
            let mut items = self.items.lock().unwrap();
            let held = self.dir.join(items.len().to_string());
            std::fs::rename(p, &held)?;
            items.push((p.to_path_buf(), held));
            Ok(())
        }
        fn restore(&self, original: &std::path::Path) -> std::io::Result<()> {
            let mut items = self.items.lock().unwrap();
            let i = items
                .iter()
                .rposition(|(o, _)| o == original)
                .ok_or_else(|| std::io::Error::other("not in trash"))?;
            let (o, held) = items.remove(i);
            std::fs::rename(held, o)
        }
    }

    fn ops_runtime() -> (Runtime<App>, std::path::PathBuf) {
        let root = app::demo_dir().parent().unwrap().to_path_buf();
        let work = root.join("work");
        std::fs::create_dir_all(work.join("dst")).unwrap();
        std::fs::write(work.join("a.txt"), "A").unwrap();
        std::fs::write(work.join("b.txt"), "B").unwrap();
        let trash_dir = root.join("trash");
        std::fs::create_dir_all(&trash_dir).unwrap();
        let trash = std::sync::Arc::new(TestTrash {
            dir: trash_dir,
            items: Default::default(),
        });
        let mut app = App::with_trash(work.clone(), Settings::default(), trash);
        app.show_sync(work.clone());
        app.set_watching(false);
        app.attach(std::sync::Arc::new(|| {}));
        let mut rt = Runtime::new(
            app,
            view::view,
            (1000.0, 640.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        (rt, work)
    }

    /// Waits until no job and no listing is in flight, answering nothing.
    fn idle(rt: &mut Runtime<App>) {
        for _ in 0..500 {
            rt.state.drain();
            let t = rt.state.explorer.active();
            if rt.state.jobs.is_empty() && !t.loading && rt.state.conflict.is_none() {
                break;
            }
            if rt.state.conflict.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }

    fn pick(rt: &mut Runtime<App>, names: &[&str]) {
        let d = rt.state.explorer.active().path().to_path_buf();
        rt.state.dispatch(Command::Select(Select::Clear));
        for n in names {
            rt.state
                .dispatch(Command::Select(Select::Toggle(trailmix_core::EntryId::of(
                    &d.join(n),
                ))));
        }
    }

    fn names(rt: &Runtime<App>) -> Vec<String> {
        rt.state
            .explorer
            .active()
            .visible()
            .map(|e| e.name.clone())
            .collect()
    }

    #[test]
    fn copy_and_paste_into_another_folder_then_undo() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.dispatch(Command::Copy);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        assert_eq!(
            std::fs::read_to_string(work.join("dst/a.txt")).unwrap(),
            "A"
        );
        assert!(
            names(&rt).contains(&"a.txt".to_string()),
            "the tab refreshed by itself"
        );
        assert!(work.join("a.txt").exists());
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(!work.join("dst/a.txt").exists());
        assert!(!names(&rt).contains(&"a.txt".to_string()));
    }

    #[test]
    fn cut_and_paste_moves_and_undo_moves_back() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["b.txt"]);
        rt.state.dispatch(Command::Cut);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        assert!(!work.join("b.txt").exists() && work.join("dst/b.txt").exists());
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(work.join("b.txt").exists() && !work.join("dst/b.txt").exists());
    }

    #[test]
    fn redo_replays_what_undo_took_back() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["b.txt"]);
        rt.state.dispatch(Command::Cut);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(work.join("b.txt").exists() && !work.join("dst/b.txt").exists());
        rt.state.dispatch(Command::Redo);
        idle(&mut rt);
        assert!(!work.join("b.txt").exists() && work.join("dst/b.txt").exists());
        // And it can be undone once more.
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(work.join("b.txt").exists() && !work.join("dst/b.txt").exists());
    }

    #[test]
    fn a_colour_filter_lists_only_that_label_and_clears() {
        let (mut rt, _work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.set_label(Some("red"));
        pick(&mut rt, &["b.txt"]);
        rt.state.set_label(Some("blue"));
        assert!(rt.state.run_command("filter.red"));
        assert_eq!(names(&rt), vec!["a.txt".to_string()]);
        // Relabelling while filtered keeps the filter current.
        pick(&mut rt, &["a.txt"]);
        rt.state.set_label(Some("blue"));
        assert!(names(&rt).is_empty());
        assert!(rt.state.run_command("filter.clear"));
        assert!(names(&rt).len() >= 3);
    }

    #[test]
    fn typing_a_name_jumps_to_the_first_match() {
        let (mut rt, _work) = ops_runtime();
        rt.state.type_ahead("b");
        let t = rt.state.explorer.active();
        let sel: Vec<String> = t
            .visible()
            .filter(|e| t.selection.contains(&e.id))
            .map(|e| e.name.clone())
            .collect();
        assert_eq!(sel, vec!["b.txt".to_string()]);
    }

    #[test]
    fn typing_a_name_far_down_the_list_scrolls_it_into_view() {
        let (mut rt, work) = ops_runtime();
        many_files(&mut rt, &work);
        let [before, max, view_h] = rt.state.scroll_pos[0].get();
        assert_eq!(before, 0.0);
        assert!(max > 0.0 && view_h > 0.0);
        for ch in ["f", "5", "5"] {
            assert!(rt.state.type_ahead(ch));
        }
        let (key, y) = rt
            .state
            .take_pending_scroll()
            .expect("type-ahead should request a scroll");
        assert_eq!(key, "list-scroll");
        assert!(y > 0.0 && y <= max, "target {y} out of (0, {max}]");
        let idx = (0..rt.state.explorer.active().display_len())
            .find(|&i| {
                matches!(
                    rt.state.explorer.active().display_row(i),
                    Some(trailmix_explorer::Row::Entry(e)) if e.name == "f55.txt"
                )
            })
            .expect("f55.txt present");
        let top = idx as f32 * view::ROW_H;
        assert!(
            top >= y && top + view::ROW_H <= y + view_h,
            "f55.txt ({top}) outside [{y}, {}]",
            y + view_h
        );
    }

    #[test]
    fn background_mode_sheds_caches_and_wakes_on_empty_path() {
        let (mut rt, _work) = ops_runtime();
        rt.state.column_cells.insert(
            ("col".into(), std::path::PathBuf::from("a")),
            (None, "v".into()),
        );
        rt.state
            .sizes
            .done
            .insert(std::path::PathBuf::from("d"), 42);
        rt.state.enter_background();
        assert!(rt.state.in_background);
        assert!(rt.state.disk_analyzers.iter().all(|da| da.graph.is_none()));
        assert!(rt.state.dupes.is_none());
        assert!(rt.state.preview.is_none());
        assert!(rt.state.column_cells.is_empty());
        assert!(rt.state.sizes.done.is_empty());
        assert!(rt.state.images.is_none());
        rt.state.open_external_path(std::path::Path::new(""));
        assert!(!rt.state.in_background);
        assert!(rt.state.run_command("app.quit"));
        assert!(rt.state.want_quit);
    }

    #[test]
    fn opening_a_zip_browses_a_copy_in_a_new_tab() {
        let (mut rt, work) = ops_runtime();
        let zip = work.join("pack.zip");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        trailmix_archive::compress(&[work.join("a.txt")], &zip, &cancel, &mut |_| {}).unwrap();
        let tabs = rt.state.explorer.tabs().len();
        rt.state.open_archive(zip.clone());
        for _ in 0..400 {
            rt.state.drain();
            if rt.state.explorer.tabs().len() > tabs {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(rt.state.explorer.tabs().len(), tabs + 1, "a tab opened");
        idle(&mut rt);
        assert!(
            names(&rt).contains(&"a.txt".to_string()),
            "{:?}",
            names(&rt)
        );
        assert_ne!(rt.state.explorer.active().path(), work.as_path());
        // The zip is untouched.
        assert!(zip.exists());
    }

    #[test]
    fn folded_groups_come_back_when_the_folder_is_shown_again() {
        let (mut rt, work) = ops_runtime();
        assert!(rt.state.run_command("view.group_kind"));
        let label = rt
            .state
            .explorer
            .active()
            .group_headings_labels()
            .into_iter()
            .next()
            .expect("a heading");
        rt.state.dispatch(Command::ToggleGroup(label.clone()));
        assert!(
            rt.state
                .folder_views
                .get(&work)
                .is_some_and(|v| v.collapsed.contains(&label))
        );
        // Leave and return: the same group is still folded.
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.sync_views();
        rt.state.dispatch(Command::Navigate(work.clone()));
        idle(&mut rt);
        rt.state.sync_views();
        assert!(
            rt.state
                .explorer
                .active()
                .collapsed_groups()
                .contains(&label)
        );
    }

    #[test]
    fn a_workspace_saves_the_tabs_and_opens_them_again() {
        let (mut rt, work) = ops_runtime();
        rt.state.dispatch(Command::NewTab);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        assert!(rt.state.run_command("workspace.save"));
        assert_eq!(rt.state.workspaces.items.len(), 1);
        // Change the tabs, then bring the workspace back.
        rt.state.dispatch(Command::CloseTab);
        assert_eq!(rt.state.explorer.tabs().len(), 1);
        assert!(rt.state.run_command("workspace.open.0"));
        idle(&mut rt);
        let paths: Vec<_> = rt
            .state
            .explorer
            .tabs()
            .iter()
            .map(|t| t.path().to_path_buf())
            .collect();
        assert_eq!(paths, vec![work.clone(), work.join("dst")]);
        assert!(rt.state.run_command("workspace.delete.0"));
        assert!(rt.state.workspaces.items.is_empty());
    }

    #[test]
    fn a_tab_dropped_below_the_bar_moves_to_a_new_window() {
        let (mut rt, work) = ops_runtime();
        rt.state.dispatch(Command::NewTab);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = opened.clone();
        rt.state.new_window = Some(Box::new(move |p| log.borrow_mut().push(p.to_path_buf())));
        let id = rt.state.explorer.active().id;
        rt.state.win_size.set([900.0, 600.0]);
        // Dragged below the bar but still over the window: a preview, never a new window.
        rt.state
            .drag_tab(id, rune::Phase::Move, 0.0, [100.0, 300.0]);
        rt.state.drag_tab(id, rune::Phase::Up, 0.0, [100.0, 300.0]);
        assert!(opened.borrow().is_empty());
        // Moving outside only previews it; the release opens the window.
        rt.state
            .drag_tab(id, rune::Phase::Move, 0.0, [100.0, 900.0]);
        assert!(opened.borrow().is_empty());
        assert!(rt.state.tab_ghost.as_ref().is_some_and(|g| g.3));
        rt.state.drag_tab(id, rune::Phase::Up, 0.0, [100.0, 900.0]);
        assert_eq!(*opened.borrow(), vec![work.join("dst")]);
        assert_eq!(rt.state.explorer.tabs().len(), 1);
        // The only tab never leaves.
        let last = rt.state.explorer.active().id;
        rt.state
            .drag_tab(last, rune::Phase::Up, 0.0, [100.0, 900.0]);
        assert_eq!(opened.borrow().len(), 1);
    }

    #[test]
    fn a_name_clash_asks_and_replace_keeps_the_old_file_recoverable() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("dst/a.txt"), "OLD").unwrap();
        pick(&mut rt, &["a.txt"]);
        rt.state.dispatch(Command::Copy);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        assert!(
            rt.state.conflict.is_some(),
            "the banner is up and the copy is waiting"
        );
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "cf-replace");
        idle(&mut rt);
        assert_eq!(
            std::fs::read_to_string(work.join("dst/a.txt")).unwrap(),
            "A"
        );
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert_eq!(
            std::fs::read_to_string(work.join("dst/a.txt")).unwrap(),
            "OLD",
            "undo brings the replaced file back"
        );
    }

    fn tm_send(rt: &Runtime<App>, path: &std::path::Path) {
        let cfg = rt.state.config_path.clone();
        trailmix_instance::send(cfg.parent().unwrap(), path).expect("the window is listening");
    }

    #[test]
    fn tm_path_opens_a_folder_in_a_new_tab_and_a_file_selects_it() {
        let (mut rt, work) = ops_runtime();
        let tabs = rt.state.explorer.tabs().len();
        tm_send(&rt, &work.join("dst"));
        for _ in 0..200 {
            rt.state.drain();
            if rt.state.explorer.tabs().len() > tabs {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(rt.state.explorer.tabs().len(), tabs + 1);
        let dst = trailmix_core::places::plain(&std::fs::canonicalize(work.join("dst")).unwrap());
        assert_eq!(rt.state.explorer.active().path(), dst.as_path());
        // A file: its folder opens with the file selected.
        tm_send(&rt, &work.join("a.txt"));
        for _ in 0..200 {
            rt.state.drain();
            if rt.state.explorer.tabs().len() > tabs + 1 && !rt.state.explorer.active().loading {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.state.drain();
        let work_c = trailmix_core::places::plain(&std::fs::canonicalize(&work).unwrap());
        assert_eq!(rt.state.explorer.active().path(), work_c.as_path());
        assert_eq!(
            rt.state.explorer.active().selected_paths(),
            vec![work_c.join("a.txt")]
        );
    }

    #[test]
    fn tm_asking_for_a_missing_path_shows_a_message_not_a_tab() {
        let (mut rt, work) = ops_runtime();
        let tabs = rt.state.explorer.tabs().len();
        tm_send(&rt, &work.join("nope"));
        for _ in 0..200 {
            rt.state.drain();
            if rt.state.notice.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            rt.state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("does not exist"))
        );
        assert_eq!(rt.state.explorer.tabs().len(), tabs);
    }

    fn show_bulk(rt: &mut Runtime<App>) {
        rt.state.run_command("file.bulk_rename");
        rt.state.sync_bulk();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn f2_on_several_files_opens_bulk_rename_and_applying_renames_all_then_undo_restores() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt", "b.txt"]);
        rt.state.run_command("file.rename"); // F2 with two selected
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.state.overlays.bulk.is_some(), "the dialog opens");
        rt.state.overlays.bulk.as_mut().unwrap().prefix = rune::TextEdit::new("2024-");
        show_bulk_sync(&mut rt);
        click(&mut rt, "bulk-apply");
        idle(&mut rt);
        assert!(work.join("2024-a.txt").exists() && work.join("2024-b.txt").exists());
        assert!(!work.join("a.txt").exists());
        assert!(rt.state.overlays.bulk.is_none());
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(work.join("a.txt").exists() && work.join("b.txt").exists());
        assert!(!work.join("2024-a.txt").exists());
    }

    fn show_bulk_sync(rt: &mut Runtime<App>) {
        rt.state.sync_bulk();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn bulk_rename_blocks_a_clash_and_numbers_in_view_order() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt", "b.txt"]);
        show_bulk(&mut rt);
        {
            let ui = rt.state.overlays.bulk.as_mut().unwrap();
            ui.find = rune::TextEdit::new("a");
            ui.replace = rune::TextEdit::new("b");
        }
        show_bulk_sync(&mut rt);
        let ui = rt.state.overlays.bulk.as_ref().unwrap();
        assert!(
            ui.problems() > 0 && !ui.can_apply(),
            "b.txt would be used twice"
        );
        click(&mut rt, "bulk-apply"); // disabled: does nothing
        assert!(work.join("a.txt").exists() && rt.state.overlays.bulk.is_some());
        // Switch to numbering instead.
        {
            let ui = rt.state.overlays.bulk.as_mut().unwrap();
            ui.find = rune::TextEdit::new("");
            ui.replace = rune::TextEdit::new("");
        }
        rt.state.bulk_set(|r| {
            r.number = trailmix_core::bulk::NumberAt::End;
            r.digits = 2;
        });
        show_bulk_sync(&mut rt);
        click(&mut rt, "bulk-apply");
        idle(&mut rt);
        assert!(work.join("a 01.txt").exists() && work.join("b 02.txt").exists());
    }

    #[test]
    fn escape_closes_the_bulk_dialog_without_renaming() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt", "b.txt"]);
        show_bulk(&mut rt);
        click(&mut rt, "bulk-cancel");
        assert!(rt.state.overlays.bulk.is_none() && work.join("a.txt").exists());
    }

    #[test]
    fn a_folder_clash_offers_merge_and_merging_keeps_both_sides_contents() {
        let (mut rt, work) = ops_runtime();
        std::fs::create_dir_all(work.join("photos")).unwrap();
        std::fs::write(work.join("photos/new.jpg"), "N").unwrap();
        std::fs::create_dir_all(work.join("dst/photos")).unwrap();
        std::fs::write(work.join("dst/photos/old.jpg"), "O").unwrap();
        rt.state.dispatch(Command::Refresh);
        idle(&mut rt);
        pick(&mut rt, &["photos"]);
        rt.state.dispatch(Command::Copy);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        assert!(
            rt.find("cf-merge").is_some(),
            "merge is offered for folders"
        );
        click(&mut rt, "cf-merge");
        idle(&mut rt);
        assert!(
            work.join("dst/photos/new.jpg").exists() && work.join("dst/photos/old.jpg").exists()
        );
    }

    #[test]
    fn a_file_clash_never_offers_merge() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("dst/a.txt"), "OLD").unwrap();
        pick(&mut rt, &["a.txt"]);
        rt.state.dispatch(Command::Copy);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        assert!(rt.find("cf-replace").is_some() && rt.find("cf-merge").is_none());
    }

    #[test]
    fn cancel_on_the_banner_stops_the_paste() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("dst/a.txt"), "OLD").unwrap();
        pick(&mut rt, &["a.txt"]);
        rt.state.dispatch(Command::Copy);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        rt.state.dispatch(Command::Paste);
        idle(&mut rt);
        click(&mut rt, "cf-cancel");
        idle(&mut rt);
        assert_eq!(
            std::fs::read_to_string(work.join("dst/a.txt")).unwrap(),
            "OLD"
        );
        assert!(
            rt.state.jobs.is_empty() && rt.state.notice.is_none(),
            "cancelling is not an error: {:?} {}",
            rt.state.notice,
            rt.state.jobs.len()
        );
    }

    #[test]
    fn delete_goes_to_the_trash_and_undo_restores_it() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt", "b.txt"]);
        rt.state.dispatch(Command::Trash);
        idle(&mut rt);
        assert!(!work.join("a.txt").exists() && !work.join("b.txt").exists());
        assert!(!names(&rt).contains(&"a.txt".to_string()));
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(work.join("a.txt").exists() && work.join("b.txt").exists());
    }

    #[test]
    fn new_folder_opens_the_rename_box_and_renaming_applies() {
        let (mut rt, work) = ops_runtime();
        rt.state.dispatch(Command::NewFolder);
        idle(&mut rt);
        assert!(work.join("New folder").is_dir());
        let t = rt.state.explorer.active();
        assert!(t.renaming.is_some(), "the new folder is being renamed");
        assert_eq!(rt.state.rename_edit.text, "New folder");
        // A refresh arriving now (the watcher, a second tab) must not close the editor.
        rt.state.dispatch(Command::Refresh);
        idle(&mut rt);
        assert!(rt.state.explorer.active().renaming.is_some());
        rt.state.rename_edit = rune::TextEdit::new("Photos");
        rt.state.dispatch(Command::CommitRename("Photos".into()));
        idle(&mut rt);
        assert!(work.join("Photos").is_dir() && !work.join("New folder").exists());
        assert!(names(&rt).contains(&"Photos".to_string()));
    }

    #[test]
    fn new_file_from_the_empty_space_menu_creates_renames_and_undoes() {
        use trailmix_explorer::menu::MenuAction;
        let (mut rt, work) = ops_runtime();
        rt.secondary_down(500.0, 560.0);
        rt.secondary_up(500.0, 560.0);
        rt.frame(1.0 / 60.0);
        click(&mut rt, "menu-newfile");
        idle(&mut rt);
        assert!(work.join("New file.txt").is_file());
        assert!(rt.state.explorer.active().renaming.is_some());
        // A second one never overwrites the first.
        rt.state.menu_pick(MenuAction::NewFile);
        idle(&mut rt);
        assert!(work.join("New file (2).txt").is_file());
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(!work.join("New file (2).txt").exists() && work.join("New file.txt").exists());
    }

    #[test]
    fn files_dropped_on_the_list_or_a_folder_row_are_copied_or_moved_there() {
        let (mut rt, work) = ops_runtime();
        let out = work.parent().unwrap().join("outside");
        std::fs::create_dir_all(&out).unwrap();
        for n in ["x.txt", "y.txt", "z.txt"] {
            std::fs::write(out.join(n), n).unwrap();
        }
        // Onto empty space in the list: copied into this folder.
        rt.drop_files(vec![out.join("x.txt")], Some((500.0, 560.0)));
        rt.frame(1.0 / 60.0);
        idle(&mut rt);
        assert!(work.join("x.txt").exists() && out.join("x.txt").exists());
        // Onto a folder row: lands inside that folder, and Shift (move) removes the source.
        let key = format!("{:x}", entry_id(&rt, "dst").0);
        let (x, y) = rt.find(&key).expect("row for dst");
        rt.drop_files_with(
            vec![out.join("y.txt")],
            Some((x, y)),
            rune::Mods {
                shift: true,
                ..Default::default()
            },
            rune::DragOperations::default()
                .with(rune::DragOperation::Copy)
                .with(rune::DragOperation::Move),
            Some(rune::DragOperation::Move),
        );
        rt.frame(1.0 / 60.0);
        idle(&mut rt);
        assert!(work.join("dst/y.txt").exists());
        assert!(!out.join("y.txt").exists(), "a move takes the source");
        assert!(!work.join("y.txt").exists());
        // Dropping a file on the folder it already lives in changes nothing.
        rt.drop_files(vec![work.join("a.txt")], Some((500.0, 560.0)));
        rt.frame(1.0 / 60.0);
        idle(&mut rt);
        assert!(!work.join("a (2).txt").exists() && !work.join("a.txt (2)").exists());
    }

    fn many_files(rt: &mut Runtime<App>, work: &std::path::Path) {
        for i in 0..60 {
            std::fs::write(work.join(format!("f{i:02}.txt")), "x").unwrap();
        }
        rt.state.dispatch(Command::Refresh);
        idle(rt);
        // The list reports its scroll range as it lays out; redraw so the bar can use it.
        rt.frame(1.0 / 60.0);
        rt.state.scroll_moved();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn in_a_full_folder_the_name_opens_the_file_menu_and_the_row_gap_the_folder_menu() {
        let (mut rt, work) = ops_runtime();
        many_files(&mut rt, &work);
        let key = format!("{:x}", entry_id(&rt, "f03.txt").0);
        let (cx, cy) = rt.find(&key).expect("row");
        // Beside the (short) name: the folder menu, with New file.
        rt.secondary_down(cx, cy);
        rt.secondary_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("menu-newfile").is_some(),
            "folder menu from the row gap"
        );
        rt.state.close_menu();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        // Selecting the row first, then right-clicking the same blank gap, keeps it selected
        // and opens its own menu instead of clearing the selection.
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        let id = entry_id(&rt, "f03.txt");
        assert!(rt.state.explorer.active().selection.contains(&id));
        rt.secondary_down(cx, cy);
        rt.secondary_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.explorer.active().selection.contains(&id));
        assert!(
            rt.find("menu-newfile").is_none(),
            "selected row gap keeps its own menu"
        );
        rt.state.close_menu();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        // On the name itself: the file's own menu.
        rt.secondary_down(60.0 + sidebar::WIDTH, cy);
        rt.secondary_up(60.0 + sidebar::WIDTH, cy);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("menu-open").is_some() && rt.find("menu-newfile").is_none());
    }

    #[test]
    fn the_scroll_bar_shows_for_long_lists_and_dragging_the_thumb_scrolls() {
        let (mut rt, work) = ops_runtime();
        assert!(
            rt.find("list-scroll-thumb").is_none(),
            "short list: no thumb"
        );
        many_files(&mut rt, &work);
        let (x, y) = rt
            .find("list-scroll-thumb")
            .expect("a thumb for a long list");
        let before = rt.state.scroll_pos[0].get()[0];
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x, y + 80.0);
        rt.pointer_up(x, y + 80.0);
        rt.frame(1.0 / 60.0);
        let after = rt.state.scroll_pos[0].get()[0];
        assert!(
            after > before + 100.0,
            "dragged 80 px of thumb: {before} -> {after}"
        );
        // Clicking the track below the thumb pages down.
        rt.state.scroll_moved();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        let (bx, by) = rt
            .find("list-scroll-bar-down")
            .expect("track below the thumb");
        let paged_from = rt.state.scroll_pos[0].get()[0];
        rt.pointer_move(bx, by);
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.scroll_pos[0].get()[0] > paged_from);
    }

    #[test]
    fn an_invalid_rename_shows_a_message_and_changes_nothing() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.dispatch(Command::BeginRename);
        rt.state.dispatch(Command::CommitRename("b.txt".into()));
        idle(&mut rt);
        assert!(
            rt.state
                .notice
                .as_deref()
                .unwrap_or("")
                .contains("already exists")
        );
        assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "A");
        assert_eq!(std::fs::read_to_string(work.join("b.txt")).unwrap(), "B");
    }

    #[test]
    fn undo_with_nothing_to_undo_says_so() {
        let (mut rt, _) = ops_runtime();
        rt.state.dispatch(Command::Undo);
        assert_eq!(rt.state.notice.as_deref(), Some("Nothing to undo"));
    }

    /// An app with live updates on, showing a fresh folder.
    fn watched_runtime() -> (Runtime<App>, std::path::PathBuf) {
        let root = app::demo_dir().parent().unwrap().to_path_buf();
        let work =
            trailmix_core::places::plain(&std::fs::canonicalize(&root).unwrap()).join("live");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("a.txt"), "A").unwrap();
        let mut app = App::new(work.clone(), Settings::default());
        app.show_sync(work.clone());
        app.attach(std::sync::Arc::new(|| {}));
        let mut rt = Runtime::new(
            app,
            view::view,
            (1000.0, 640.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        (rt, work)
    }

    /// Polls like the real event loop until `done` holds, or fails after a generous timeout.
    fn wait_until(rt: &mut Runtime<App>, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..2000 {
            rt.state.drain();
            if done(&rt.state) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("timed out waiting for: {what}");
    }

    fn has(s: &App, name: &str) -> bool {
        s.explorer.active().visible().any(|e| e.name == name)
    }

    #[test]
    fn files_created_and_deleted_outside_the_app_show_up_by_themselves() {
        let (mut rt, work) = watched_runtime();
        assert!(has(&rt.state, "a.txt") && !has(&rt.state, "b.txt"));
        std::fs::write(work.join("b.txt"), "B").unwrap();
        wait_until(&mut rt, "b.txt to appear", |s| has(s, "b.txt"));
        std::fs::remove_file(work.join("a.txt")).unwrap();
        wait_until(&mut rt, "a.txt to disappear", |s| !has(s, "a.txt"));
    }

    #[test]
    fn an_outside_change_keeps_your_selection() {
        let (mut rt, work) = watched_runtime();
        let a = trailmix_core::EntryId::of(&work.join("a.txt"));
        rt.state.dispatch(Command::Select(Select::Only(a)));
        std::fs::write(work.join("zzz.txt"), "Z").unwrap();
        wait_until(&mut rt, "zzz.txt to appear", |s| has(s, "zzz.txt"));
        assert!(rt.state.explorer.active().selection.contains(&a));
    }

    #[test]
    fn navigating_moves_the_watch_to_the_new_folder() {
        let (mut rt, work) = watched_runtime();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        rt.state.dispatch(Command::Navigate(work.join("sub")));
        wait_until(&mut rt, "sub to load", |s| !s.explorer.active().loading);
        std::fs::write(work.join("sub/inner.txt"), "I").unwrap();
        wait_until(&mut rt, "inner.txt to appear", |s| has(s, "inner.txt"));
        // The old folder is no longer watched: a change there must not disturb this tab.
        std::fs::write(work.join("elsewhere.txt"), "E").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        rt.state.drain();
        assert!(!has(&rt.state, "elsewhere.txt"));
        assert_eq!(rt.state.explorer.active().path(), work.join("sub"));
    }

    #[test]
    fn deleting_the_open_folder_shows_an_error_instead_of_stale_files() {
        let (mut rt, work) = watched_runtime();
        std::fs::create_dir_all(work.join("gone")).unwrap();
        std::fs::write(work.join("gone/f.txt"), "F").unwrap();
        rt.state.dispatch(Command::Navigate(work.join("gone")));
        wait_until(&mut rt, "gone to load", |s| has(s, "f.txt"));
        std::fs::remove_dir_all(work.join("gone")).unwrap();
        wait_until(&mut rt, "an error for the missing folder", |s| {
            s.explorer.active().error.is_some()
        });
    }

    // ---- context menu, zip, copy as path, properties

    fn entry_id(rt: &Runtime<App>, name: &str) -> trailmix_core::EntryId {
        trailmix_core::EntryId::of(&rt.state.explorer.active().path().join(name))
    }

    #[test]
    fn right_clicking_a_file_selects_it_and_opens_the_menu_and_escape_closes_it() {
        use trailmix_explorer::menu::MenuAction;
        let (mut rt, _work) = ops_runtime();
        let key = format!("{:x}", entry_id(&rt, "a.txt").0);
        let (_, y) = rt.find(&key).expect("row for a.txt");
        let x = 60.0 + sidebar::WIDTH; // on the name; the empty part of the row opens the folder menu
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(1.0 / 60.0);
        let m = rt.state.menu.as_ref().expect("menu opened");
        assert!(m.items.iter().any(|i| matches!(
            i,
            trailmix_explorer::menu::MenuItem::Action {
                action: MenuAction::CopyPath,
                enabled: true,
                ..
            }
        )));
        assert!(m.items.iter().any(|i| matches!(
            i,
            trailmix_explorer::menu::MenuItem::Action {
                action: MenuAction::Compress,
                enabled: true,
                ..
            }
        )));
        assert_eq!(rt.state.explorer.active().selected_paths().len(), 1);
        rt.state.close_menu();
        assert!(rt.state.menu.is_none());
    }

    #[test]
    fn copy_as_path_puts_the_path_on_the_clipboard() {
        use trailmix_explorer::menu::MenuAction;
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.menu_pick(MenuAction::CopyPath);
        assert_eq!(
            rt.state.take_clipboard().as_deref(),
            Some(work.join("a.txt").to_string_lossy().as_ref())
        );
        assert!(rt.state.take_clipboard().is_none(), "taken once");
    }

    #[test]
    fn compress_then_extract_round_trips_and_undo_removes_the_zip() {
        use trailmix_explorer::menu::MenuAction;
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt", "b.txt"]);
        rt.state.menu_pick(MenuAction::Compress);
        idle(&mut rt);
        let zip = std::fs::read_dir(&work)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|x| x == "zip"))
            .expect("a zip was created");
        assert!(names(&rt).contains(&zip.file_name().unwrap().to_string_lossy().to_string()));
        // Extract it into its own folder.
        rt.state
            .dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                &zip,
            ))));
        rt.state.menu_pick(MenuAction::Extract);
        idle(&mut rt);
        let stem = zip.file_stem().unwrap().to_string_lossy().to_string();
        assert_eq!(
            std::fs::read_to_string(work.join(&stem).join("a.txt")).unwrap(),
            "A"
        );
        assert_eq!(
            std::fs::read_to_string(work.join(&stem).join("b.txt")).unwrap(),
            "B"
        );
        // Undo the extraction, then the compression.
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(!work.join(&stem).exists());
        rt.state.dispatch(Command::Undo);
        idle(&mut rt);
        assert!(!zip.exists());
        assert!(
            work.join("a.txt").exists() && work.join("b.txt").exists(),
            "originals are untouched"
        );
    }

    #[test]
    fn properties_fill_in_and_close() {
        use trailmix_explorer::menu::MenuAction;
        let (mut rt, _work) = ops_runtime();
        pick(&mut rt, &["a.txt", "b.txt"]);
        rt.state.menu_pick(MenuAction::Properties);
        for _ in 0..400 {
            rt.state.drain();
            if rt.state.props.as_ref().is_some_and(|p| p.details.done) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let p = rt.state.props.as_ref().expect("panel");
        assert!(p.details.done);
        assert_eq!(p.details.size, 2);
        rt.state.close_properties();
        assert!(rt.state.props.is_none());
    }

    #[test]
    fn the_menu_works_from_the_keyboard() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.open_menu_at_selection();
        let first = rt.state.menu.as_ref().unwrap().hot.expect("highlight");
        rt.state.menu_move(1);
        assert_ne!(rt.state.menu.as_ref().unwrap().hot, Some(first));
        rt.state.menu_move(-1);
        assert_eq!(rt.state.menu.as_ref().unwrap().hot, Some(first));
        // Walk to Copy as path and run it.
        for _ in 0..20 {
            let m = rt.state.menu.as_ref().unwrap();
            if matches!(
                m.items[m.hot.unwrap()],
                trailmix_explorer::menu::MenuItem::Action {
                    action: trailmix_explorer::menu::MenuAction::CopyPath,
                    ..
                }
            ) {
                break;
            }
            rt.state.menu_move(1);
        }
        rt.state.menu_activate();
        assert!(rt.state.menu.is_none());
        assert_eq!(
            rt.state.take_clipboard().as_deref(),
            Some(work.join("a.txt").to_string_lossy().as_ref())
        );
    }

    // ---- shortcuts, palette, settings

    fn cmd_key(c: char, shift: bool) -> KeyEvent {
        KeyEvent {
            key: Key::Command(c),
            mods: rune::Mods {
                cmd: true,
                shift,
                ..Default::default()
            },
        }
    }

    #[test]
    fn a_shortcut_runs_its_command_through_the_keymap() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        assert!(handle_key(&mut rt.state, &cmd_key('c', true))); // Mod+Shift+C = copy as path
        assert_eq!(
            rt.state.take_clipboard().as_deref(),
            Some(work.join("a.txt").to_string_lossy().as_ref())
        );
    }

    #[test]
    fn the_palette_finds_runs_and_closes() {
        let (mut rt, work) = ops_runtime();
        rt.state.open_palette();
        assert!(
            rt.state.overlays.palette.as_ref().unwrap().items.len() > 20,
            "empty query lists everything"
        );
        rt.state.overlays.palette.as_mut().unwrap().query = rune::TextEdit::new("new fol");
        rt.state.palette_refresh();
        let first = rt.state.overlays.palette.as_ref().unwrap().items[0].clone();
        assert_eq!(first.id, "file.new_folder");
        assert!(
            !first.keys.is_empty(),
            "the shortcut is shown next to the command"
        );
        rt.state.palette_run();
        assert!(rt.state.overlays.palette.is_none());
        idle(&mut rt);
        assert!(work.join("New folder").is_dir());
    }

    #[test]
    fn the_palette_opens_from_its_shortcut_and_arrows_move() {
        let (mut rt, _work) = ops_runtime();
        assert!(handle_key(&mut rt.state, &cmd_key('p', true)));
        assert!(rt.state.overlays.palette.is_some());
        rt.state.palette_move(1);
        assert_eq!(rt.state.overlays.palette.as_ref().unwrap().sel, 1);
        rt.state.palette_move(-2);
        let n = rt.state.overlays.palette.as_ref().unwrap().items.len();
        assert_eq!(
            rt.state.overlays.palette.as_ref().unwrap().sel,
            n - 1,
            "wraps"
        );
    }

    #[test]
    fn changing_a_shortcut_takes_effect_persists_and_can_be_reset() {
        let (mut rt, _work) = ops_runtime();
        rt.state.open_settings();
        rt.state.start_recording("file.copy");
        assert!(rt.state.record_key(&cmd_key('k', false)));
        assert_eq!(
            rt.state
                .keymap
                .lookup(&trailmix_commands::Chord::parse("Mod+K").unwrap()),
            Some("file.copy")
        );
        assert_eq!(
            rt.state
                .keymap
                .lookup(&trailmix_commands::Chord::parse("Mod+C").unwrap()),
            None
        );
        let saved = Settings::load(&rt.state.config_path).settings();
        assert_eq!(
            saved.keybindings.get("file.copy"),
            Some(&vec!["Mod+K".to_string()])
        );
        rt.state.reset_shortcut("file.copy");
        assert_eq!(
            rt.state
                .keymap
                .lookup(&trailmix_commands::Chord::parse("Mod+C").unwrap()),
            Some("file.copy")
        );
    }

    #[test]
    fn recording_refuses_bare_letters_and_escape_cancels() {
        let (mut rt, _work) = ops_runtime();
        rt.state.open_settings();
        rt.state.start_recording("file.copy");
        let bare = KeyEvent {
            key: Key::Left,
            mods: Default::default(),
        };
        assert!(rt.state.record_key(&bare));
        assert!(
            rt.state
                .overlays
                .settings
                .as_ref()
                .unwrap()
                .recording
                .is_some(),
            "still waiting"
        );
        assert!(rt.state.notice.is_some());
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        assert!(rt.state.record_key(&esc));
        assert!(
            rt.state
                .overlays
                .settings
                .as_ref()
                .unwrap()
                .recording
                .is_none()
        );
        assert!(rt.state.settings.keybindings.is_empty(), "nothing changed");
    }

    #[test]
    fn settings_theme_and_hidden_files_apply_and_persist() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join(".secret"), "s").unwrap();
        rt.state.set_theme_by_id("trailmix-light");
        assert!(!rt.state.theme.dark);
        rt.state.set_default_hidden(true);
        idle(&mut rt);
        assert!(names(&rt).contains(&".secret".to_string()));
        let saved = Settings::load(&rt.state.config_path).settings();
        assert_eq!(saved.theme, "trailmix-light");
        assert!(saved.show_hidden_files);
    }

    #[test]
    fn animation_speed_defaults_fast_and_is_set_from_settings_and_saved() {
        let (mut rt, _w) = ops_runtime();
        assert_eq!(rt.state.settings.animation_speed, 2.0);
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "anim-Off");
        assert_eq!(rt.state.settings.animation_speed, 0.0);
        click(&mut rt, "anim-Faster");
        assert_eq!(rt.state.settings.animation_speed, 4.0);
        let saved = Settings::load(&rt.state.config_path).settings();
        assert_eq!(saved.animation_speed, 4.0);
        rt.frame(1.0 / 60.0); // the view applies it without trouble
    }

    #[test]
    fn a_session_restores_tabs_split_and_ratio_and_skips_vanished_folders() {
        let (mut rt, work) = ops_runtime();
        let gone = work.join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        let sess = trailmix_settings::session::Session {
            window: [900.0, 600.0],
            tabs: vec![work.clone(), gone.clone(), work.join("dst")],
            active: 2,
            partner: Some(0),
            pinned: vec![2],
            split_ratio: 0.3,
            ..Default::default()
        };
        std::fs::remove_dir(&gone).unwrap();
        rt.state.restore_session(&sess);
        let fx: Vec<_> = std::mem::take(&mut rt.state.startup);
        assert!(!fx.is_empty());
        let ex = &rt.state.explorer;
        assert_eq!(ex.tabs().len(), 2, "the vanished folder is skipped");
        assert_eq!(ex.active().path(), work.join("dst"));
        assert_eq!(ex.partner().unwrap().path(), work.as_path());
        assert_eq!(rt.state.split_ratio, 0.3);
        // Saving writes next to the settings file and only when something changed.
        rt.state.win_size.set([900.0, 600.0]);
        rt.state.save_session(10.0);
        let saved = trailmix_settings::session::Session::load(
            &rt.state.config_path.with_file_name("session.toml"),
        );
        assert_eq!(saved.tabs.len(), 2);
        assert_eq!(saved.split_ratio, 0.3);
    }

    #[test]
    fn searching_in_files_lists_matching_files_with_the_line() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("dst/notes.txt"), "one\ntwo needle here\n").unwrap();
        rt.state.begin_search();
        rt.state.set_search_contents(true);
        rt.state.search.as_mut().unwrap().query = rune::TextEdit::new("needle");
        rt.state.sync_overlays();
        wait_search(&mut rt);
        let f = rt.state.search.as_ref().unwrap();
        assert!(f.contents && f.deep);
        assert_eq!(f.hits.len(), 1, "{:?}", f.hits);
        assert_eq!(f.hits[0].line.as_ref().unwrap().0, 2);
        // The folder list itself is not narrowed by the query in this mode.
        assert_eq!(rt.state.explorer.active().filter, "");
    }

    #[test]
    fn pinning_a_folder_adds_it_to_the_sidebar_and_clicking_it_navigates_and_it_can_be_unpinned() {
        let (mut rt, work) = ops_runtime();
        rt.state.refresh_places();
        // Pin "dst" from its context menu entry (selects it first).
        let dst = work.join("dst");
        rt.state
            .dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                &dst,
            ))));
        rt.state.menu_pick(trailmix_explorer::menu::MenuAction::Pin);
        assert_eq!(rt.state.settings.favorites, vec![dst.clone()]);
        // Pinning twice does nothing; the background menu pins the open folder.
        rt.state.pin(dst.clone());
        assert_eq!(rt.state.settings.favorites.len(), 1);
        assert!(Settings::load(&rt.state.config_path).settings().favorites == vec![dst.clone()]);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "pin-0");
        idle(&mut rt);
        assert_eq!(rt.state.explorer.active().path(), dst.as_path());
        click(&mut rt, "pin-0-unpin");
        assert!(rt.state.settings.favorites.is_empty());
        // The sidebar can be switched off.
        assert!(rt.state.run_command("view.sidebar"));
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("sidebar").is_none());
    }

    #[test]
    fn glass_row_colours_and_properties_popup_toggle_from_settings_and_persist() {
        let (mut rt, work) = ops_runtime();
        assert!(!rt.state.settings.glass && rt.state.settings.color_code_rows);
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "glass-on");
        assert!(rt.state.settings.glass);
        assert!(
            rt.find("glass-wash-a").is_some(),
            "the colour wash is drawn"
        );
        // The list of settings is longer than the dialog: narrow it to reach the row.
        let search = |rt: &mut Runtime<App>, q: &str| {
            rt.state.overlays.settings.as_mut().unwrap().query = rune::TextEdit::new(q);
            rt.invalidate();
        };
        search(&mut rt, "tint");
        click(&mut rt, "tint-off");
        assert!(!rt.state.settings.color_code_rows);
        search(&mut rt, "");
        click(&mut rt, "glass-off");
        assert!(rt.find("glass-wash-a").is_none());
        let saved = Settings::load(&rt.state.config_path).settings();
        assert!(!saved.glass && !saved.color_code_rows);
        // Properties is a popup over the list now, and Esc closes it.
        rt.state.close_settings();
        rt.state
            .dispatch(Command::Select(Select::Only(trailmix_core::EntryId::of(
                &work.join("a.txt"),
            ))));
        rt.state.dispatch(Command::Properties);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("props-layer").is_some() && rt.find("properties").is_some());
        rt.state.close_properties();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("props-layer").is_none());
    }

    #[test]
    fn sorting_and_grouping_are_per_folder_over_global_defaults() {
        let (mut rt, work) = ops_runtime();
        let a = rt.state.explorer.active().path().to_path_buf();
        let b = work.join("other");
        std::fs::create_dir_all(&b).unwrap();
        // Choose a sort and a grouping in folder A.
        rt.state
            .dispatch(Command::SortBy(trailmix_core::SortKey::Size));
        rt.state
            .dispatch(Command::SetGroup(trailmix_core::group::GroupBy::Kind));
        assert_eq!(
            rt.state.explorer.active().sort.key,
            trailmix_core::SortKey::Size
        );
        // Folder B has no choices of its own: it shows the defaults.
        rt.state.dispatch(Command::Navigate(b.clone()));
        settle(&mut rt);
        assert_eq!(
            rt.state.explorer.active().sort.key,
            trailmix_core::SortKey::Name
        );
        assert_eq!(
            rt.state.explorer.active().group,
            trailmix_core::group::GroupBy::None
        );
        // Back in A, its own choices return.
        rt.state.dispatch(Command::Navigate(a.clone()));
        settle(&mut rt);
        assert_eq!(
            rt.state.explorer.active().sort.key,
            trailmix_core::SortKey::Size
        );
        assert_eq!(
            rt.state.explorer.active().group,
            trailmix_core::group::GroupBy::Kind
        );
        // And they survive a restart.
        let file = rt.state.config_path.with_file_name("folder_views.toml");
        let again = trailmix_settings::views::FolderViews::load(&file);
        assert!(again.get(&a).is_some() && again.get(&b).is_none());
        // Changing the global default moves folders that have no choice of their own.
        rt.state
            .set_default_group(trailmix_core::group::GroupBy::Name);
        rt.state.dispatch(Command::Navigate(b.clone()));
        settle(&mut rt);
        assert_eq!(
            rt.state.explorer.active().group,
            trailmix_core::group::GroupBy::Name
        );
        // Choosing the default again in a folder drops its own choice.
        rt.state
            .dispatch(Command::SetGroup(trailmix_core::group::GroupBy::Name));
        assert!(rt.state.folder_views.get(&b).is_none());
        // Reset returns folder A to the defaults.
        rt.state.dispatch(Command::Navigate(a.clone()));
        settle(&mut rt);
        rt.state.run_command("view.reset_folder");
        assert_eq!(
            rt.state.explorer.active().sort.key,
            trailmix_core::SortKey::Name
        );
        assert!(rt.state.folder_views.get(&a).is_none());
    }

    #[test]
    fn settings_shows_the_running_version() {
        let (mut rt, _w) = ops_runtime();
        rt.state.open_settings();
        rt.frame(1.0 / 60.0);
        rt.state.overlays.settings.as_mut().unwrap().query = rune::TextEdit::new("version");
        rt.invalidate();
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("app-version").is_some(), "version label");
        assert!(rt.find("check-updates").is_some(), "check button");
    }

    #[test]
    fn popup_windows_can_be_moved_by_their_title_and_stay_on_screen() {
        let (mut rt, _w) = ops_runtime();
        rt.state.open_settings();
        rt.frame(1.0 / 60.0);
        rt.invalidate();
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let before = rt.find("settings").expect("settings dialog");
        let (x, y) = rt.find("settings-handle").expect("title handle");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 60.0, y + 10.0);
        rt.pointer_up(x + 60.0, y + 10.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let after = rt.find("settings").expect("settings dialog");
        assert!(
            (after.0 - before.0 - 60.0).abs() < 2.0,
            "{before:?} -> {after:?}"
        );
        assert!((after.1 - before.1 - 10.0).abs() < 2.0);
        // Dragged far outside the window, it is held inside.
        rt.state
            .dialog_offsets
            .insert("settings", (-9999.0, 9999.0));
        rt.invalidate();
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let (px, py) = rt.find("settings").expect("settings dialog");
        assert!(px > 0.0 && py < 640.0);
    }

    #[test]
    fn a_downloaded_update_becomes_ready_to_install() {
        let (mut rt, _w) = ops_runtime();
        let r = trailmix_update::Release {
            version: trailmix_update::Version(9, 9, 9, 0),
            tag: "v9.9.9".into(),
            page: "https://example.invalid".into(),
            installer_name: "x.exe".into(),
            installer_url: String::new(),
            sha256_url: String::new(),
        };
        rt.state
            .tx
            .send(app::Msg::UpdateDownloaded {
                release: r,
                res: Ok(std::path::PathBuf::from("x.exe")),
                then_install: false,
            })
            .unwrap();
        wait_for(&mut rt, "the download", |s| {
            matches!(s.update, update::Update::Ready(..))
        });
    }

    #[test]
    fn grid_view_is_per_folder_and_the_default_follows_settings() {
        let (mut rt, work) = ops_runtime();
        rt.state.win_size.set([1000.0, 640.0]);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("tiles").is_none() && rt.find("rows").is_some());
        assert!(!rt.state.grid_for(&work));
        assert!(rt.state.run_command("view.grid"));
        assert!(rt.state.grid_for(&work));
        assert!(
            !rt.state.grid_for(&work.join("dst")),
            "other folders keep the default"
        );
        rt.invalidate();
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("tiles").is_some(), "the grid is drawn");
        assert!(rt.find("rows").is_none());
        assert!(grid::columns(&rt.state, false) >= 2);
        // Back to the default removes the folder's own choice.
        assert!(rt.state.run_command("view.grid"));
        assert!(rt.state.folder_views.get(&work).is_none());
        // Changing the default changes every folder without its own choice.
        rt.state.set_default_view(true);
        assert!(rt.state.grid_for(&work.join("dst")));
    }

    #[test]
    fn the_duplicate_finder_keeps_one_copy_and_trashes_the_rest() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("c.txt"), "A").unwrap(); // same content as a.txt
        assert!(rt.state.run_command("tools.duplicates"));
        wait_for(&mut rt, "the scan", |s| {
            s.dupes.as_ref().is_some_and(|d| d.groups.is_some())
        });
        let d = rt.state.dupes.as_ref().unwrap();
        assert_eq!(d.groups.as_ref().unwrap().len(), 1);
        assert!(d.marked.contains(&work.join("c.txt")) && d.marked.len() == 1);
        // The only kept copy cannot be ticked.
        rt.state.toggle_dupe(&work.join("a.txt"));
        assert_eq!(rt.state.dupes.as_ref().unwrap().marked.len(), 1);
        assert!(rt.state.notice.is_some());
        rt.state.trash_dupes();
        wait_for(&mut rt, "the trash job", |_| !work.join("c.txt").exists());
        assert!(work.join("a.txt").exists() && work.join("b.txt").exists());
        assert!(rt.state.dupes.is_none());
    }

    #[test]
    fn folder_sizes_are_measured_in_the_background_when_enabled() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("dst/inside.bin"), vec![1u8; 1234]).unwrap();
        rt.state.sync_folder_sizes();
        assert!(
            rt.state.sizes.get(&work.join("dst")).is_none(),
            "off by default"
        );
        rt.state.set_show_folder_sizes(true);
        for _ in 0..1000 {
            rt.state.drain();
            rt.state.sync_folder_sizes();
            if rt.state.sizes.get(&work.join("dst")).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(rt.state.sizes.get(&work.join("dst")), Some(1234));
        // A change inside the folder makes its size stale.
        rt.state.sizes.invalidate(&work.join("dst"));
        assert!(rt.state.sizes.get(&work.join("dst")).is_none());
    }

    #[test]
    fn colour_labels_apply_to_the_selection_persist_and_follow_renames() {
        let (mut rt, work) = ops_runtime();
        let a = work.join("a.txt");
        rt.state.dispatch(Command::RevealAndSelect(a.clone()));
        wait_for(&mut rt, "the selection", |s| {
            s.explorer.active().selected_paths() == vec![a.clone()]
        });
        assert!(rt.state.run_command("tag.red"));
        assert_eq!(rt.state.tags.get(&a), Some("red"));
        // Saved beside the settings and read back.
        rt.state.tags = Default::default();
        rt.state.load_tags();
        assert_eq!(rt.state.tags.get(&a), Some("red"));
        // A rename keeps the label (the undo record says: the new name goes back to the old).
        let renamed = work.join("z.txt");
        rt.state.follow_moves(&[trailmix_core::ops::Undo::MoveBack {
            from: renamed.clone(),
            to: a.clone(),
        }]);
        assert_eq!(rt.state.tags.get(&renamed), Some("red"));
        assert!(rt.state.tags.get(&a).is_none());
        assert!(
            rt.state.run_command("tag.clear"),
            "nothing selected now is reported, not a crash"
        );
        assert!(!rt.state.run_command("tag.nonsense"));
    }

    #[test]
    fn tabs_can_be_pinned_reordered_and_reopened() {
        let (mut rt, work) = ops_runtime();
        rt.state.dispatch(Command::NewTab);
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        let ids: Vec<_> = rt.state.explorer.tabs().iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), 2);
        // Dragging the first tab past half a tab width swaps it with its neighbour.
        rt.state
            .drag_tab(ids[0], rune::Phase::Down, 0.0, [0.0, 0.0]);
        rt.state
            .drag_tab(ids[0], rune::Phase::Move, 70.0, [70.0, 0.0]);
        let after: Vec<_> = rt.state.explorer.tabs().iter().map(|t| t.id).collect();
        assert_eq!(after, vec![ids[1], ids[0]]);
        assert_eq!(
            rt.state.explorer.active().id,
            ids[1],
            "the active tab stays active"
        );
        // A pinned tab refuses to close, and is remembered in the session.
        rt.state.toggle_pin_active_tab();
        rt.state.dispatch(Command::CloseTab);
        assert_eq!(rt.state.explorer.tabs().len(), 2);
        assert!(rt.state.notice.is_some());
        assert_eq!(rt.state.session_snapshot().pinned, vec![0]);
        rt.state.toggle_pin_active_tab();
        // Close, then bring it back where it was.
        let gone = rt.state.explorer.active().path().to_path_buf();
        rt.state.dispatch(Command::CloseTab);
        assert_eq!(rt.state.explorer.tabs().len(), 1);
        rt.state.reopen_closed_tab();
        wait_for(&mut rt, "the tab", |s| {
            s.explorer.active().path() == gone.as_path()
        });
        assert_eq!(rt.state.explorer.tabs().len(), 2);
    }

    #[test]
    fn the_release_notes_open_on_request_and_close_with_got_it() {
        let (mut rt, _w) = ops_runtime();
        assert!(rt.state.run_command("app.whats_new"));
        rt.invalidate();
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("news").is_some(), "the dialog is open");
        assert!(rt.find("news-handle").is_some(), "and can be moved");
        let (x, y) = rt.find("news-close").expect("Got it");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.whats_new.is_none());
    }

    #[test]
    fn top_bar_has_no_select_button_and_settings_sections_filter_cleanly() {
        let (mut rt, _w) = ops_runtime();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("select-mode").is_none());

        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("settings-nav").is_some());
        assert!(rt.find("theme-trailmix-midnight").is_some());
        assert!(rt.find("recents-limit-inc").is_some());

        click(&mut rt, "settings-sec-recents");
        assert!(rt.find("recents-limit-inc").is_some());
        assert!(rt.find("theme-trailmix-midnight").is_none());

        click(&mut rt, "settings-sec-updates");
        assert!(rt.find("app-version").is_some());
        assert!(rt.find("recents-limit-inc").is_none());

        click(&mut rt, "settings-sec-all");
        assert!(rt.find("theme-trailmix-midnight").is_some());
        assert!(rt.find("app-version").is_some());
    }

    #[test]
    fn many_tabs_do_not_push_the_bar_buttons_away() {
        let (mut rt, _w) = ops_runtime();
        rt.frame(1.0 / 60.0);
        let before = rt.presented("settings-open").expect("settings button").0;
        for _ in 0..40 {
            rt.state.dispatch(trailmix_explorer::Command::NewTab);
        }
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        let after = rt.presented("settings-open").expect("settings button").0;
        assert_eq!(before, after, "the settings button moved");
    }

    #[test]
    fn the_update_check_is_scheduled_after_the_interval_plus_a_random_delay() {
        let (mut rt, _w) = ops_runtime();
        rt.state.settings.update_interval_secs = 0;
        rt.state.tick_update_check(10.0);
        assert!(
            rt.state.next_update_check.is_none(),
            "start only: nothing scheduled"
        );
        rt.state.interval_edit = rune::TextEdit::new("3600");
        rt.state.commit_update_interval();
        assert_eq!(rt.state.settings.update_interval_secs, 3600);
        rt.state.tick_update_check(100.0);
        let at = rt.state.next_update_check.expect("scheduled");
        assert!(
            (100.0 + 3600.0..=100.0 + 3600.0 + 300.0).contains(&at),
            "{at}"
        );
        // Nothing runs before it is due.
        rt.state.tick_update_check(200.0);
        assert_eq!(rt.state.next_update_check, Some(at));
        // Too-small values are raised to the minimum, and the box shows what was used.
        rt.state.interval_edit = rune::TextEdit::new("5x");
        rt.state.commit_update_interval();
        assert_eq!(rt.state.settings.update_interval_secs, 60);
        assert_eq!(rt.state.interval_edit.text, "60");
        // Turning checks off cancels it.
        rt.state.set_check_updates(false);
        rt.state.tick_update_check(300.0);
        assert!(rt.state.next_update_check.is_none());
    }

    #[test]
    fn an_available_update_is_offered_in_the_status_bar() {
        let (mut rt, _w) = ops_runtime();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("update-install").is_none());
        let r = trailmix_update::Release {
            version: trailmix_update::Version(9, 9, 9, 0),
            tag: "v9.9.9".into(),
            page: "https://example.invalid".into(),
            installer_name: "Trailmix-Setup-9.9.9.exe".into(),
            installer_url: String::new(),
            sha256_url: String::new(),
        };
        rt.state
            .tx
            .send(app::Msg::UpdateChecked {
                release: Some(r),
                newest: None,
                manual: false,
            })
            .unwrap();
        wait_for(&mut rt, "the update", |s| {
            matches!(s.update, update::Update::Available(_))
        });
        // Input makes the runtime rebuild the view with the new state.
        let (hx, hy) = rt.find("place-0").expect("a sidebar place");
        rt.pointer_move(hx, hy);
        rt.pointer_down(hx, hy);
        rt.pointer_up(hx, hy);
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("update-install").is_some(), "update chip");
        assert!(!matches!(rt.state.update, update::Update::Idle));
    }

    #[test]
    fn a_narrow_sidebar_clips_the_drive_name_instead_of_the_free_space() {
        let (mut rt, _w) = ops_runtime();
        let drive_path = std::path::PathBuf::from(if cfg!(windows) { "Z:\\" } else { "/mnt/net" });
        let drives = vec![trailmix_core::places::Place {
            name: "A rather long network drive name".into(),
            path: drive_path.clone(),
        }];
        let found = vec![(
            drive_path,
            trailmix_core::places::Space {
                total: 500_000_000_000,
                free: 123_000_000_000,
            },
        )];
        rt.state
            .tx
            .send(app::Msg::PlacesReady {
                drives: Some(drives),
                space: found,
            })
            .expect("send drive space");
        wait_for(&mut rt, "drive space", |s| !s.drive_space.is_empty());
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("drives-refresh").is_some());
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find("sidebar-divider").expect("sidebar divider");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x - 200.0, y);
        rt.pointer_up(x - 200.0, y);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.sidebar_width(), sidebar::MIN_W);
        // The content sits in the middle of the row: equal space above and below.
        let row_rect = rt.presented("drive-0").expect("drive row").0;
        let top_name = rt.presented("drive-0-name").expect("drive name").0;
        let bar = rt.presented("drive-0-bar").expect("usage bar").0;
        let above = top_name[1] - row_rect[1];
        let below = (row_rect[1] + row_rect[3]) - (bar[1] + bar[3]);
        assert!(
            (above - below).abs() < 3.0,
            "padding above {above} but below {below}"
        );
        let place = rt.presented("place-0").expect("place row").0;
        let pname = rt.presented("place-0-name").expect("place name").0;
        assert!(
            ((pname[1] + pname[3] / 2.0) - (place[1] + place[3] / 2.0)).abs() < 1.5,
            "place name {pname:?} is not centred in its row {place:?}"
        );
        let name = rt.presented("drive-0-name").expect("drive name");
        let free = rt.presented("drive-0-free").expect("free space");
        assert!(
            name.0[1] + name.0[3] <= free.0[1] + 0.5,
            "name {:?} overlaps free space {:?}",
            name.0,
            free.0
        );
    }

    #[test]
    fn dragging_the_sidebar_edge_resizes_it_and_it_is_remembered() {
        let (mut rt, _w) = ops_runtime();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let before = rt.state.sidebar_width();
        assert_eq!(before, sidebar::WIDTH);
        let (x, y) = rt.find("sidebar-divider").expect("sidebar divider");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 60.0, y);
        rt.pointer_up(x + 60.0, y);
        rt.frame(1.0 / 60.0);
        assert!((rt.state.sidebar_width() - (before + 60.0)).abs() < 2.0);
        let saved = Settings::load(&rt.state.config_path).settings();
        assert!((saved.sidebar_width - rt.state.sidebar_width()).abs() < 0.5);
        rt.state.set_sidebar_width(10_000.0);
        assert_eq!(rt.state.sidebar_width(), sidebar::MAX_W);
        rt.state.set_sidebar_width(1.0);
        assert_eq!(rt.state.sidebar_width(), sidebar::MIN_W);
    }

    #[test]
    fn title_bar_buttons_stay_clear_of_the_window_buttons() {
        let (mut rt, _w) = ops_runtime();
        let cap = 3.0 * rune::Titlebar::CAPTION_BUTTON_WIDTH;
        let mut insets = rune::ChromeInsets::default();
        insets.trailing = cap;
        insets.height = view::TAB_H;
        rt.set_chrome_insets(insets);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (x, _) = rt.find("settings-open").expect("settings button");
        assert!(
            x < 1000.0 - cap,
            "settings button at {x} is under the window buttons"
        );
    }

    #[test]
    fn material_strengths_can_be_adjusted_and_are_saved() {
        let (mut rt, _w) = ops_runtime();
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.settings.surface_opacity, 72);
        // The list is longer than the dialog: narrow it to the material rows.
        rt.state.overlays.settings.as_mut().unwrap().query = rune::TextEdit::new("material");
        rt.invalidate();
        click(&mut rt, "opacity-dec");
        click(&mut rt, "opacity-dec");
        assert_eq!(rt.state.settings.surface_opacity, 62);
        click(&mut rt, "tint-strength-inc");
        assert_eq!(rt.state.settings.tint_strength, 110);
        let saved = Settings::load(&rt.state.config_path).settings();
        assert_eq!((saved.surface_opacity, saved.tint_strength), (62, 110));
        // Stays within its range.
        for _ in 0..30 {
            rt.state.step_surface_opacity(-5);
        }
        assert_eq!(rt.state.settings.surface_opacity, 20);
    }

    #[test]
    fn window_material_is_chosen_in_settings_and_saved_for_the_next_start() {
        let (mut rt, _w) = ops_runtime();
        assert_eq!(rt.state.settings.window_material, "none");
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        // Blur exists on Windows and Linux; elsewhere nothing can be chosen.
        let blur_ok = trailmix_material::support(rt.state.os, trailmix_material::Kind::Blur)
            != trailmix_material::Support::No;
        click(&mut rt, "material-blur");
        if blur_ok {
            assert_eq!(rt.state.settings.window_material, "blur");
            assert_eq!(
                Settings::load(&rt.state.config_path)
                    .settings()
                    .window_material,
                "blur"
            );
        } else {
            assert_eq!(rt.state.settings.window_material, "none");
        }
        // A material this system lacks cannot be chosen.
        #[cfg(target_os = "linux")]
        {
            click(&mut rt, "material-mica");
            assert_eq!(rt.state.settings.window_material, "blur");
        }
        // Choosing one queues the backdrop for the window and asks for no restart.
        assert_eq!(rt.state.pending_backdrop.is_some(), blur_ok);
        assert!(
            !glass::material_of(trailmix_material::Kind::parse("typo")).is_active(),
            "unknown names are plain windows"
        );
        // The aurora themes exist and are selectable.
        rt.state.set_theme_by_id("trailmix-aurora-night");
        assert!(rt.state.theme.dark);
        rt.state.set_theme_by_id("trailmix-aurora-day");
        assert!(!rt.state.theme.dark);
    }

    // ---- preview pane

    #[test]
    fn preview_is_off_by_default_and_follows_the_selection_when_on() {
        let (mut rt, work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.sync_preview();
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.settings.show_preview);
        assert!(rt.find("preview-panel").is_none() && rt.state.preview.is_none());

        assert!(rt.state.run_command("view.preview"));
        pick(&mut rt, &["a.txt"]);
        rt.state.sync_preview();
        wait_until(&mut rt, "preview text", |s| {
            matches!(
                s.preview.as_ref().and_then(|p| p.content.as_ref()),
                Some(trailmix_core::preview::Preview::Text { .. })
            )
        });
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("preview-panel").is_some());
        assert!(
            Settings::load(&rt.state.config_path)
                .settings()
                .show_preview
        );

        // Two items selected: nothing to preview.
        pick(&mut rt, &["a.txt", "b.txt"]);
        rt.state.sync_preview();
        assert!(rt.state.preview.is_none());
        let _ = work;

        // Off again: the pane goes away.
        assert!(rt.state.run_command("view.preview"));
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("preview-panel").is_none());
    }

    #[test]
    fn dragging_the_divider_resizes_the_pane_and_it_is_remembered() {
        let (mut rt, _work) = ops_runtime();
        rt.state.set_preview(true);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        let before = rt.state.settings.preview_width;
        let (x, y) = rt.find("preview-divider").expect("divider");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x - 100.0, y);
        rt.pointer_up(x - 100.0, y);
        rt.frame(1.0 / 60.0);
        assert!((rt.state.settings.preview_width - (before + 100.0)).abs() < 2.0);
        let saved = Settings::load(&rt.state.config_path).settings();
        assert!((saved.preview_width - rt.state.settings.preview_width).abs() < 0.5);
        // Far past the limits: clamped.
        rt.state.set_preview_width(10_000.0);
        assert_eq!(rt.state.settings.preview_width, preview::MAX_W);
    }

    // ---- search

    fn type_search(rt: &mut Runtime<App>, q: &str) {
        rt.state.begin_search();
        rt.state.search.as_mut().unwrap().query = rune::TextEdit::new(q);
        rt.state.sync_overlays();
    }

    fn wait_search(rt: &mut Runtime<App>) {
        for _ in 0..400 {
            rt.state.drain();
            if rt.state.search.as_ref().is_some_and(|f| f.end.is_some()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("search did not finish");
    }

    #[test]
    fn typing_in_search_narrows_the_folder_and_closing_restores_it() {
        let (mut rt, _work) = ops_runtime();
        let all = names(&rt);
        assert!(all.len() >= 3);
        type_search(&mut rt, "a.t");
        assert_eq!(names(&rt), ["a.txt"]);
        rt.state.close_search();
        assert_eq!(names(&rt), all);
    }

    #[test]
    fn the_shortcut_opens_search_and_escape_closes_it() {
        let (mut rt, _work) = ops_runtime();
        assert!(handle_key(&mut rt.state, &cmd_key('f', false)));
        assert!(rt.state.search.is_some());
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        assert!(handle_key(&mut rt.state, &esc));
        assert!(rt.state.search.is_none());
    }

    #[test]
    fn subfolder_search_lists_matches_and_opening_one_shows_it_selected() {
        let (mut rt, work) = ops_runtime();
        std::fs::create_dir_all(work.join("dst/inner")).unwrap();
        std::fs::write(work.join("dst/inner/needle.txt"), "n").unwrap();
        rt.state.begin_search();
        rt.state.set_search_deep(true);
        rt.state.search.as_mut().unwrap().query = rune::TextEdit::new("needle");
        rt.state.sync_overlays();
        wait_search(&mut rt);
        let hits = rt.state.search.as_ref().unwrap().hits.clone();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, work.join("dst/inner/needle.txt"));
        rt.state.open_hit(0);
        idle(&mut rt);
        assert!(rt.state.search.is_none());
        assert_eq!(rt.state.explorer.active().path(), work.join("dst/inner"));
        assert_eq!(
            rt.state.explorer.active().selected_paths(),
            vec![work.join("dst/inner/needle.txt")]
        );
    }

    #[test]
    fn a_stale_search_result_is_ignored() {
        let (mut rt, work) = ops_runtime();
        std::fs::write(work.join("dst/zzz.txt"), "z").unwrap();
        rt.state.begin_search();
        rt.state.set_search_deep(true);
        rt.state.search.as_mut().unwrap().query = rune::TextEdit::new("zzz");
        rt.state.sync_overlays();
        let old = rt.state.search.as_ref().unwrap().token;
        rt.state.search.as_mut().unwrap().query = rune::TextEdit::new("a.txt");
        rt.state.sync_overlays();
        rt.state.search_batch(
            old,
            vec![trailmix_core::search::Hit {
                path: work.join("dst/zzz.txt"),
                is_dir: false,
                line: None,
            }],
        );
        wait_search(&mut rt);
        let hits = &rt.state.search.as_ref().unwrap().hits;
        assert!(
            hits.iter()
                .all(|h| h.path.file_name().unwrap() != "zzz.txt"),
            "{hits:?}"
        );
    }

    // ---- real key routing (hooks wired the way `rune::run` wires them)

    fn live(rt: &mut Runtime<App>) {
        rt.poll = Some(poll);
        rt.on_key = Some(on_key);
    }

    fn press(rt: &mut Runtime<App>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
    }

    fn type_text(rt: &mut Runtime<App>, text: &str) {
        for ch in text.chars() {
            press(rt, Key::Text(ch.to_string()));
        }
    }

    #[test]
    fn typing_into_the_palette_narrows_the_list_through_real_key_events() {
        let (mut rt, _work) = ops_runtime();
        live(&mut rt);
        rt.key(cmd_key('p', true));
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.overlays.palette.is_some(),
            "the shortcut opened it"
        );
        let all = rt.state.overlays.palette.as_ref().unwrap().items.len();
        type_text(&mut rt, "new fol");
        let p = rt.state.overlays.palette.as_ref().unwrap();
        assert_eq!(p.query.text, "new fol", "typing reached the box");
        assert!(p.items.len() < all);
        assert_eq!(p.items[0].id, "file.new_folder");
        press(&mut rt, Key::Escape);
        assert!(rt.state.overlays.palette.is_none(), "Escape closes it");
    }

    #[test]
    fn the_search_box_takes_typing_right_after_the_shortcut() {
        let (mut rt, _work) = ops_runtime();
        live(&mut rt);
        rt.key(cmd_key('f', false));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.search.is_some());
        type_text(&mut rt, "a.t");
        assert_eq!(rt.state.search.as_ref().unwrap().query.text, "a.t");
        assert_eq!(names(&rt), ["a.txt"], "the list narrowed as it was typed");
        press(&mut rt, Key::Escape);
        assert!(rt.state.search.is_none());
    }

    #[test]
    fn escape_while_recording_cancels_only_the_recording() {
        let (mut rt, _work) = ops_runtime();
        live(&mut rt);
        rt.state.open_settings();
        rt.state.start_recording("file.copy");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Escape);
        let ui = rt
            .state
            .overlays
            .settings
            .as_ref()
            .expect("settings stays open");
        assert!(ui.recording.is_none());
        press(&mut rt, Key::Escape);
        assert!(
            rt.state.overlays.settings.is_none(),
            "a second Escape closes the dialog"
        );
    }

    #[test]
    fn a_new_shortcut_is_recorded_from_a_real_key_press() {
        let (mut rt, _work) = ops_runtime();
        live(&mut rt);
        rt.state.open_settings();
        rt.state.start_recording("file.copy");
        rt.frame(1.0 / 60.0);
        rt.key(cmd_key('k', false));
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state
                .keymap
                .lookup(&trailmix_commands::Chord::parse("Mod+K").unwrap()),
            Some("file.copy")
        );
        assert!(
            rt.state
                .overlays
                .settings
                .as_ref()
                .unwrap()
                .recording
                .is_none()
        );
    }

    #[test]
    fn the_address_box_takes_typing_right_after_its_shortcut() {
        let (mut rt, _work) = ops_runtime();
        live(&mut rt);
        rt.key(cmd_key('l', false));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.editing_address);
        type_text(&mut rt, "zz");
        assert!(
            rt.state.address.text.ends_with("zz"),
            "{}",
            rt.state.address.text
        );
    }

    #[test]
    fn wildcards_work_in_the_folder_filter_too() {
        let (mut rt, _work) = ops_runtime();
        rt.state.begin_search();
        rt.state.search.as_mut().unwrap().query = rune::TextEdit::new("*.txt");
        rt.state.sync_overlays();
        assert_eq!(names(&rt), ["a.txt", "b.txt"]);
    }

    // ---- plugins

    fn example_plugin_dir(name: &str) -> std::path::PathBuf {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/hello");
        let root = app::demo_dir().parent().unwrap().join(name);
        let dst = root.join("hello");
        std::fs::create_dir_all(&dst).unwrap();
        for f in ["plugin.toml", "plugin.wasm"] {
            std::fs::copy(src.join(f), dst.join(f)).unwrap();
        }
        root
    }

    fn wait_for(rt: &mut Runtime<App>, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..1000 {
            rt.state.drain();
            if done(&rt.state) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn the_example_plugin_adds_palette_commands_loads_lazily_and_answers() {
        let (mut rt, work) = ops_runtime();
        let dir = example_plugin_dir("lazy");
        rt.state.start_plugins(&dir);
        let info = rt.state.plugins.as_ref().unwrap().info();
        assert_eq!(info.len(), 1);
        assert_eq!(
            info[0].status,
            trailmix_plugin::Status::Unloaded,
            "nothing ran at startup"
        );
        // Its commands are in the palette, with their shortcut.
        rt.state.open_palette();
        rt.state.overlays.palette.as_mut().unwrap().query = rune::TextEdit::new("hello greet");
        rt.state.palette_refresh();
        let top = rt.state.overlays.palette.as_ref().unwrap().items[0].clone();
        assert_eq!(top.id, "hello.greet");
        assert!(top.keys.ends_with("+H"), "{}", top.keys);
        rt.state.palette_run();
        wait_for(&mut rt, "the plugin's answer", |s| s.info.is_some());
        let msg = rt.state.info.clone().unwrap();
        assert!(msg.starts_with("Hello from a Rust plugin!"), "{msg}");
        assert!(
            msg.contains(work.file_name().unwrap().to_str().unwrap()),
            "it was told the open folder: {msg}"
        );
        assert_eq!(
            rt.state.plugins.as_ref().unwrap().info()[0].status,
            trailmix_plugin::Status::Running
        );
        // A second command goes to the clipboard.
        assert!(rt.state.run_command("hello.copy_folder"));
        wait_for(&mut rt, "the copy", |s| s.clipboard_out.is_some());
        assert_eq!(
            rt.state.take_clipboard().as_deref(),
            Some(work.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn switching_a_plugin_off_removes_its_commands_and_is_remembered() {
        let (mut rt, _work) = ops_runtime();
        rt.state.start_plugins(&example_plugin_dir("toggle"));
        assert!(rt.state.keymap.chords_for("hello.greet").len() == 1);
        rt.state.set_plugin_enabled("hello", false);
        assert!(rt.state.extra_commands.is_empty());
        assert!(rt.state.keymap.chords_for("hello.greet").is_empty());
        assert_eq!(
            Settings::load(&rt.state.config_path)
                .settings()
                .disabled_plugins,
            ["hello"]
        );
        rt.state.run_command("hello.greet");
        assert!(rt.state.info.is_none(), "nothing ran");
        assert!(
            rt.state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("switched off")),
            "{:?}",
            rt.state.notice
        );
        rt.state.set_plugin_enabled("hello", true);
        assert_eq!(rt.state.extra_commands.len(), 2);
    }

    #[test]
    fn a_plugin_command_can_join_the_right_click_menu_for_files_only() {
        use trailmix_explorer::menu::{MenuAction, MenuItem, Target};
        let (mut rt, work) = ops_runtime();
        let root = app::demo_dir().parent().unwrap().join("menuplug");
        let d = root.join("menuer");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("plugin.toml"),
            "id = \"menuer\"\nname = \"Menuer\"\nversion = \"1\"\napi_version = 1\nentry = \"p.wasm\"\n[[commands]]\nid = \"menuer.go\"\ntitle = \"Menuer: go\"\nmenu = \"file\"\n",
        )
        .unwrap();
        std::fs::write(
            d.join("p.wasm"),
            r#"(module (memory (export "memory") 1) (func (export "alloc") (param i32) (result i32) (i32.const 0))
               (func (export "on_command") (param i32 i32) (result i64) (i64.const 0)))"#,
        )
        .unwrap();
        rt.state.start_plugins(&root);
        let has_item = |rt: &Runtime<App>| {
            rt.state.menu.as_ref().is_some_and(|m| {
                m.items.iter().any(|i| {
                    matches!(i, MenuItem::Action { action: MenuAction::Plugin(_), label, .. } if *label == "Menuer: go")
                })
            })
        };
        let file = trailmix_core::EntryId::of(&work.join("a.txt"));
        rt.state.open_menu(10.0, 10.0, Target::Entry(file));
        assert!(has_item(&rt), "a file's menu lists it");
        assert_eq!(rt.state.plugin_menu, vec!["menuer.go".to_string()]);
        let dir = trailmix_core::EntryId::of(&work.join("dst"));
        rt.state.open_menu(10.0, 10.0, Target::Entry(dir));
        assert!(!has_item(&rt), "a folder's menu does not");
        rt.state.open_menu(10.0, 10.0, Target::Background);
        assert!(!has_item(&rt));
        // A bad placement is refused when the manifest is read.
        assert!(
            trailmix_plugin::Manifest::parse(
                "id = \"x\"\nname = \"X\"\nversion = \"1\"\napi_version = 1\nentry = \"p.wasm\"\n[[commands]]\nid = \"x.a\"\ntitle = \"A\"\nmenu = \"sideways\"\n"
            )
            .is_err()
        );
    }

    #[test]
    fn a_plugin_fills_a_column_and_a_shortcut_it_cannot_use_is_left_for_the_app() {
        let (mut rt, work) = ops_runtime();
        let root = app::demo_dir().parent().unwrap().join("colplug");
        let d = root.join("colr");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("plugin.toml"),
            "id = \"colr\"\nname = \"Colr\"\nversion = \"1\"\napi_version = 1\nentry = \"p.wasm\"\npermissions = [\"columns\"]\n[[commands]]\nid = \"colr.go\"\ntitle = \"Colr: go\"\nwhen = \"selection\"\nkeys = [\"Mod+Alt+J\"]\n[[columns]]\nid = \"colr.tag\"\ntitle = \"Tag\"\n",
        )
        .unwrap();
        // Every cell it computes is "X" (a one-entry reply is padded with blanks, so only the
        // first path is asserted on).
        let reply = r#"{"values":["X"]}"#;
        std::fs::write(
            d.join("p.wasm"),
            format!(
                r#"(module (memory (export "memory") 1) (data (i32.const 0) "{}")
                   (func (export "alloc") (param i32) (result i32) (i32.const 4096))
                   (func (export "on_command") (param i32 i32) (result i64) (i64.const 0))
                   (func (export "on_columns") (param i32 i32) (result i64) (i64.const {})))"#,
                reply.replace('"', "\\\""),
                reply.len()
            ),
        )
        .unwrap();
        rt.state.start_plugins(&root);
        // Off until the user turns it on.
        assert!(rt.state.shown_plugin_columns().is_empty());
        rt.state.toggle_column("colr.tag");
        assert_eq!(rt.state.shown_plugin_columns().len(), 1);
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("col-colr.tag").is_some());
        rt.state.sync_columns();
        wait_for(&mut rt, "a cell", |s| {
            s.column_cells.values().any(|(_, v)| v == "X")
        });
        // Nothing selected: its shortcut does not apply, so the key is not taken.
        assert!(rt.state.explorer.active().selected_paths().is_empty());
        rt.state.plugin_trigger = (trailmix_plugin::Via::Shortcut, Some("Ctrl+Alt+J".into()));
        assert!(!rt.state.run_command("colr.go"));
        // From the palette it explains itself instead.
        rt.state.plugin_trigger = Default::default();
        assert!(rt.state.run_command("colr.go"));
        assert_eq!(rt.state.notice.as_deref(), Some("Select something first"));
        let _ = work;
    }

    #[test]
    fn the_checksum_command_hashes_the_selected_file_in_properties() {
        let (mut rt, work) = ops_runtime();
        // Nothing selected: it says so instead of opening an empty panel.
        assert!(rt.state.run_command("file.checksum"));
        assert!(rt.state.props.is_none());
        pick(&mut rt, &["a.txt"]);
        assert!(rt.state.run_command("file.checksum"));
        wait_for(&mut rt, "the checksum", |s| {
            s.props
                .as_ref()
                .is_some_and(|p| matches!(p.checksum, app::Checksum::Done(_)))
        });
        let want = trailmix_core::checksum::sha256_hex(
            &work.join("a.txt"),
            &std::sync::atomic::AtomicBool::new(false),
        );
        let Some(app::Checksum::Done(got)) = rt.state.props.as_ref().map(|p| p.checksum.clone())
        else {
            panic!("no checksum");
        };
        assert_eq!(Some(got), want);
        // A folder shows what is inside it instead.
        rt.state.close_properties();
        pick(&mut rt, &["dst"]);
        rt.state
            .menu_pick(trailmix_explorer::menu::MenuAction::Properties);
        wait_for(&mut rt, "the folder's sizes", |s| {
            s.props.as_ref().is_some_and(|p| p.details.done)
        });
        assert!(rt.state.props.as_ref().unwrap().file.is_none());
    }

    #[test]
    fn space_looks_at_the_selection_and_closes_again() {
        let (mut rt, _work) = ops_runtime();
        rt.on_key = Some(on_key);
        press(&mut rt, Key::Text(" ".into()));
        assert!(!rt.state.quick_look, "nothing selected: nothing to look at");
        pick(&mut rt, &["a.txt"]);
        press(&mut rt, Key::Text(" ".into()));
        assert!(rt.state.quick_look);
        rt.state.sync_preview();
        wait_for(&mut rt, "the preview", |s| {
            s.preview.as_ref().is_some_and(|p| p.content.is_some())
        });
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("quick-look").is_some());
        press(&mut rt, Key::Text(" ".into()));
        assert!(!rt.state.quick_look);
        // The pane stayed off, so the preview is released with it.
        rt.state.sync_preview();
        assert!(rt.state.preview.is_none());
        press(&mut rt, Key::Text(" ".into()));
        press(&mut rt, Key::Escape);
        assert!(!rt.state.quick_look);
    }

    #[test]
    fn the_install_command_asks_first_and_the_new_commands_appear_after_yes() {
        let (mut rt, work) = ops_runtime();
        let src = work.join("flowy");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            "id = \"flowy\"\nname = \"Flowy\"\nversion = \"1\"\napi_version = 1\nentry = \"p.wasm\"\n[[commands]]\nid = \"flowy.go\"\ntitle = \"Go\"\n",
        )
        .unwrap();
        std::fs::write(src.join("p.wasm"), "(module)").unwrap();
        let pkg = work.join("flowy.tmplugin");
        trailmix_archive::compress(
            &[src],
            &pkg,
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        rt.state.show_sync(work.clone());
        pick(&mut rt, &["flowy.tmplugin"]);
        rt.state.begin_plugin_install();
        wait_for(&mut rt, "the confirmation", |s| s.plugin_install.is_some());
        assert_eq!(rt.state.plugin_install.as_ref().unwrap().id, "flowy");
        assert!(
            rt.state.extra_commands.is_empty(),
            "nothing is installed before the answer"
        );
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("pinstall").is_some());
        rt.state.confirm_plugin_install();
        assert!(rt.state.plugin_install.is_none());
        assert!(rt.state.extra_commands.iter().any(|c| c.id == "flowy.go"));
        // Saying no to an update installs nothing and keeps version 1.
        let src2 = work.join("flowy-v2");
        std::fs::create_dir_all(&src2).unwrap();
        std::fs::write(
            src2.join("plugin.toml"),
            "id = \"flowy\"\nname = \"Flowy\"\nversion = \"2\"\napi_version = 1\nentry = \"p.wasm\"\n[[commands]]\nid = \"flowy.go\"\ntitle = \"Go\"\n",
        )
        .unwrap();
        std::fs::write(src2.join("p.wasm"), "(module)").unwrap();
        let pkg2 = work.join("flowy-v2.tmplugin");
        trailmix_archive::compress(
            &[src2],
            &pkg2,
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        rt.state.show_sync(work.clone());
        pick(&mut rt, &["flowy-v2.tmplugin"]);
        rt.state.begin_plugin_install();
        wait_for(&mut rt, "the confirmation", |s| s.plugin_install.is_some());
        assert_eq!(
            rt.state
                .plugin_install
                .as_ref()
                .unwrap()
                .replaces
                .as_deref(),
            Some("flowy")
        );
        rt.state.cancel_plugin_install();
        assert!(rt.state.plugin_install.is_none());
        let installed = rt.state.plugins.as_ref().unwrap().info();
        assert_eq!(installed[0].version, "1");
    }

    #[test]
    fn the_address_bar_opens_folders_and_explains_what_it_cannot_reach() {
        let (mut rt, work) = ops_runtime();
        rt.state.address = rune::TextEdit::new(work.join("dst").to_string_lossy().into_owned());
        rt.state.commit_address_edit();
        assert_eq!(
            rt.state.explorer.active().path(),
            work.join("dst").as_path()
        );
        rt.state.address = rune::TextEdit::new("/definitely/not/here");
        rt.state.commit_address_edit();
        assert!(
            rt.state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("not a folder"))
        );
        // A server address that this system cannot handle says why instead of failing quietly.
        rt.state.connect_plan(
            trailmix_core::network::plan(
                "sftp://box/x",
                trailmix_core::network::Platform::Windows,
                None,
            ),
            "sftp://box/x",
        );
        assert!(
            rt.state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("Name the user"))
        );
        // A finished connection opens the place and pins it.
        rt.state.connected(work.clone(), true, None);
        assert!(rt.state.settings.favorites.contains(&work));
        rt.state
            .connected(work.clone(), true, Some("timed out".into()));
        assert!(
            rt.state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("timed out"))
        );
    }

    #[test]
    fn the_theme_editor_applies_colours_live_saves_a_theme_and_imports_files() {
        let (mut rt, _work) = ops_runtime();
        let before = rt.state.theme.clone();
        rt.state.run_command("theme.edit");
        let accent = {
            let ed = rt
                .state
                .overlays
                .theme_editor
                .as_mut()
                .expect("editor opens");
            let i = ed
                .working
                .tokens
                .all()
                .iter()
                .position(|(n, _)| *n == "accent")
                .unwrap();
            ed.fields[i] = rune::TextEdit::new("#123456");
            ed.name = rune::TextEdit::new("My Test Theme");
            i
        };
        let _ = accent;
        assert!(rt.state.sync_theme_editor());
        assert_eq!(rt.state.theme.tokens.accent.0, "#123456", "live");
        // A half-typed colour changes nothing.
        rt.state.overlays.theme_editor.as_mut().unwrap().fields[0] = rune::TextEdit::new("#12");
        rt.state.sync_theme_editor();
        assert_eq!(rt.state.theme.tokens.bg_window, before.tokens.bg_window);
        // Cancel puts the old theme back.
        rt.state.cancel_theme_editor();
        assert_eq!(rt.state.theme, before);
        // Save keeps it as a chosen, reloadable theme.
        rt.state.run_command("theme.edit");
        rt.state.overlays.theme_editor.as_mut().unwrap().name =
            rune::TextEdit::new("My Test Theme");
        rt.state.save_theme_editor();
        assert_eq!(rt.state.theme.id, "my-test-theme");
        assert_eq!(rt.state.settings.theme, "my-test-theme");
        assert!(
            rt.state
                .all_themes()
                .iter()
                .any(|t| t.id == "my-test-theme")
        );
        rt.state.custom_themes.clear();
        rt.state.load_custom_themes();
        assert!(
            rt.state
                .custom_themes
                .iter()
                .any(|t| t.id == "my-test-theme")
        );
        // A theme file is imported; garbage is refused and a built-in id is never replaced.
        let dir = app::demo_dir().parent().unwrap().join("themefiles");
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = trailmix_theme::Theme::nord();
        t.name = "Imported".into();
        std::fs::write(dir.join("t.toml"), t.to_toml()).unwrap();
        rt.state.import_theme_file(&dir.join("t.toml"));
        assert!(
            rt.state
                .custom_themes
                .iter()
                .any(|x| x.id == "my-trailmix-nord"),
            "{:?} {:?}",
            rt.state.notice,
            rt.state
                .custom_themes
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<_>>()
        );
        std::fs::write(dir.join("bad.toml"), "id = ").unwrap();
        rt.state.import_theme_file(&dir.join("bad.toml"));
        assert!(
            rt.state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("not a valid"))
        );
    }

    #[test]
    fn a_plugin_that_spins_forever_never_freezes_the_app_and_is_reported() {
        let (mut rt, _work) = ops_runtime();
        let root = app::demo_dir().parent().unwrap().join("spin");
        let d = root.join("spin");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("plugin.toml"),
            "id = \"spin\"\nname = \"Spin\"\nversion = \"1\"\napi_version = 1\nentry = \"p.wasm\"\n[[commands]]\nid = \"spin.go\"\ntitle = \"Spin\"\n",
        )
        .unwrap();
        std::fs::write(
            d.join("p.wasm"),
            r#"(module (memory (export "memory") 1) (func (export "alloc") (param i32) (result i32) (i32.const 0))
               (func (export "on_command") (param i32 i32) (result i64) (loop $l (br $l)) (i64.const 0)))"#,
        )
        .unwrap();
        rt.state.start_plugins(&root);
        let t = std::time::Instant::now();
        assert!(rt.state.run_command("spin.go"));
        assert!(
            t.elapsed() < std::time::Duration::from_millis(500),
            "the UI thread was not held up"
        );
        // The rest of the app keeps working meanwhile.
        pick(&mut rt, &["a.txt"]);
        rt.state.run_command("file.copy_path");
        assert!(rt.state.take_clipboard().is_some());
        wait_for(&mut rt, "the failure notice", |s| {
            s.notice
                .as_deref()
                .is_some_and(|n| n.contains("spin failed"))
        });
    }

    #[test]
    fn a_theme_change_reaches_running_plugins_without_breaking_anything() {
        let (mut rt, _work) = ops_runtime();
        rt.state.start_plugins(&example_plugin_dir("theme"));
        rt.state.run_command("hello.greet");
        wait_for(&mut rt, "the plugin to answer", |s| s.info.is_some());
        rt.state.set_theme_by_id("trailmix-light");
        rt.state.run_command("hello.greet");
        rt.state.info = None;
        wait_for(&mut rt, "the second answer", |s| s.info.is_some());
        assert!(rt.state.notice.is_none(), "{:?}", rt.state.notice);
    }

    // ---- feedback round

    fn hover(rt: &mut Runtime<App>, key: &str) -> rune::Cursor {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element `{key}`"));
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        rt.cursor()
    }

    #[test]
    fn the_pointer_changes_shape_over_buttons_but_not_over_plain_rows() {
        let (mut rt, _work) = ops_runtime();
        assert_eq!(hover(&mut rt, "new-tab"), rune::Cursor::Pointer);
        assert_eq!(hover(&mut rt, "refresh"), rune::Cursor::Pointer);
        assert_eq!(hover(&mut rt, "group"), rune::Cursor::Pointer);
        assert_eq!(
            hover(&mut rt, "forward"),
            rune::Cursor::NotAllowed,
            "nothing to go forward to"
        );
        let key = format!("{:x}", entry_id(&rt, "a.txt").0);
        assert_eq!(
            hover(&mut rt, &key),
            rune::Cursor::Default,
            "file rows keep the arrow"
        );
    }

    #[test]
    fn group_commands_work_from_the_palette_and_the_button() {
        let (mut rt, _work) = ops_runtime();
        assert_eq!(
            rt.state.explorer.active().display_len(),
            rt.state.explorer.active().visible_len()
        );
        assert!(rt.state.run_command("view.group_kind"));
        let t = rt.state.explorer.active();
        assert_eq!(t.group, trailmix_core::group::GroupBy::Kind);
        assert!(t.display_len() > t.visible_len(), "headings were added");
        rt.frame(1.0 / 60.0);
        click(&mut rt, "group"); // cycles to the next choice
        assert_eq!(
            rt.state.explorer.active().group,
            trailmix_core::group::GroupBy::Modified
        );
        rt.state.run_command("view.group_none");
        assert_eq!(
            rt.state.explorer.active().display_len(),
            rt.state.explorer.active().visible_len()
        );
    }

    #[test]
    fn a_grouped_list_still_selects_the_clicked_file() {
        let (mut rt, _work) = ops_runtime();
        rt.state.run_command("view.group_kind");
        rt.state.explorer.active();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        let key = format!("{:x}", entry_id(&rt, "b.txt").0);
        click(&mut rt, &key);
        assert_eq!(rt.state.explorer.active().selected_paths().len(), 1);
        assert!(rt.state.explorer.active().selected_paths()[0].ends_with("b.txt"));
    }

    #[test]
    fn searching_in_settings_narrows_every_section() {
        let (mut rt, _work) = ops_runtime();
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("shortcut-nav.back").is_some());
        assert!(
            rt.find("theme-trailmix-midnight").is_some(),
            "all built-in themes are offered"
        );
        let search = |rt: &mut Runtime<App>, q: &str| {
            rt.state.overlays.settings.as_mut().unwrap().query = rune::TextEdit::new(q);
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        };
        search(&mut rt, "copy as");
        assert!(rt.find("shortcut-file.copy_path").is_some());
        assert!(rt.find("shortcut-file.paste").is_none());
        assert!(
            rt.find("theme-trailmix-dark").is_none(),
            "Appearance is hidden when nothing there matches"
        );
        search(&mut rt, "theme");
        assert!(rt.find("theme-trailmix-dark").is_some());
        assert!(rt.find("shortcut-file.copy").is_none());
        let keys = rt.state.shortcut_text("file.new_folder");
        search(&mut rt, &keys);
        assert!(
            rt.find("shortcut-file.new_folder").is_some(),
            "searching by the key itself works"
        );
        search(&mut rt, "zzzzqq");
        assert!(
            rt.find("shortcut-file.copy").is_none() && rt.find("theme-trailmix-dark").is_none()
        );
    }

    #[test]
    fn open_with_opens_its_submenu_and_choosing_the_chooser_gives_feedback() {
        let (mut rt, _work) = ops_runtime();
        pick(&mut rt, &["a.txt"]);
        rt.state.open_menu(
            100.0,
            100.0,
            trailmix_explorer::menu::Target::Entry(entry_id(&rt, "a.txt")),
        );
        {
            let m = rt.state.menu.as_mut().unwrap();
            m.apps.clear();
            m.chooser = true;
        }
        rt.state.toggle_open_with();
        assert!(
            rt.state.menu.as_ref().unwrap().sub_open,
            "the submenu opens first"
        );
        rt.state.menu_open_with(None);
        assert!(rt.state.menu.is_none());
        assert_eq!(rt.state.info.as_deref(), Some("Opening the app chooser…"));
    }

    fn split_with_dst_on_the_left() -> (Runtime<App>, std::path::PathBuf) {
        let (mut rt, work) = ops_runtime();
        rt.state.run_command("view.split");
        rt.state.dispatch(Command::Navigate(work.join("dst")));
        idle(&mut rt);
        for _ in 0..200 {
            rt.state.drain();
            if rt.state.explorer.partner().is_some_and(|p| !p.loading) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        (rt, work)
    }

    #[test]
    fn group_headings_fold_in_the_second_pane_too() {
        use trailmix_core::group::GroupBy;
        let (mut rt, _work) = split_with_dst_on_the_left();
        rt.state.dispatch(Command::SetGroup(GroupBy::Kind));
        rt.state.dispatch(Command::SwapPane);
        rt.state.dispatch(Command::SetGroup(GroupBy::Kind));
        rt.state.dispatch(Command::SwapPane);
        idle(&mut rt);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        // Each pane has its own Group button.
        assert!(rt.find("pane-group").is_some() && rt.find("p-pane-group").is_some());
        // The passive pane (original folder) shows a.txt and b.txt under "Documents".
        let before = rt.state.explorer.partner().unwrap().display_len();
        click(&mut rt, "p-group-Documents");
        let after = rt.state.explorer.active().display_len();
        assert!(
            after < before,
            "{before} -> {after}: the clicked pane folded"
        );
        assert_eq!(
            rt.state
                .explorer
                .partner()
                .unwrap()
                .path()
                .file_name()
                .unwrap(),
            "dst"
        );
    }

    #[test]
    fn a_split_draws_two_panes_and_clicking_the_other_one_focuses_it() {
        let (mut rt, work) = split_with_dst_on_the_left();
        assert!(rt.find("p-pane").is_some(), "second pane is drawn");
        // The other pane (the original folder) lists a.txt; click it.
        let key = format!("p-{:x}", trailmix_core::EntryId::of(&work.join("a.txt")).0);
        let (x, y) = rt.find(&key).expect("a.txt in the other pane");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.explorer.active().path(), work.as_path());
        assert_eq!(
            rt.state.explorer.active().selected_paths(),
            vec![work.join("a.txt")]
        );
        assert_eq!(
            rt.state.explorer.partner().unwrap().path(),
            work.join("dst")
        );
    }

    #[test]
    fn dragging_the_split_divider_resizes_the_panes() {
        let (mut rt, _work) = split_with_dst_on_the_left();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find("split-divider").expect("divider");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 150.0, y);
        rt.pointer_up(x + 150.0, y);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.split_ratio > 0.6, "{}", rt.state.split_ratio);
        let (x2, _) = rt.find("split-divider").unwrap();
        assert!(x2 > x + 100.0, "the divider moved: {x} -> {x2}");
    }

    #[test]
    fn right_clicking_empty_space_opens_the_folder_menu() {
        let (mut rt, _work) = ops_runtime();
        // Well below the two files, and (in an empty folder) anywhere in the list.
        for (x, y) in [
            (500.0, 560.0),
            (900.0, 300.0),
            (60.0 + sidebar::WIDTH, 600.0),
        ] {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            rt.frame(1.0 / 60.0);
            assert!(rt.state.menu.is_some(), "no menu at {x},{y}");
            rt.state.close_menu();
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn panes_keep_their_screen_sides_when_focus_moves() {
        let (mut rt, work) = split_with_dst_on_the_left();
        let a = trailmix_core::EntryId::of(&work.join("a.txt")).0;
        let (x0, _) = rt.find(&format!("p-{a:x}")).expect("a.txt, right pane");
        assert!(x0 > 500.0, "the original folder sits on the right");
        rt.pointer_move(x0, 200.0);
        rt.state.run_command("pane.swap");
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        // Now focused, its rows lose the `p-` prefix but must not change sides.
        rt.frame(0.5); // let any layout animation finish
        rt.frame(0.5);
        let (x1, _) = rt.find(&format!("p-{a:x}")).expect("a.txt, focused");
        assert!(
            x1 > 500.0,
            "still on the right after taking focus: {x1} {x0}"
        );
        assert_eq!(rt.state.explorer.active().path(), work.as_path());
    }

    #[test]
    fn moving_focus_keeps_every_pane_element_identity() {
        let (mut rt, _work) = split_with_dst_on_the_left();
        let keys = [
            "pane",
            "p-pane",
            "rows",
            "p-rows",
            "list-scroll",
            "p-list-scroll",
        ];
        let before: Vec<_> = keys.iter().map(|k| rt.find(k).is_some()).collect();
        rt.state.run_command("pane.swap");
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        let after: Vec<_> = keys.iter().map(|k| rt.find(k).is_some()).collect();
        assert_eq!(before, after, "keys are tied to the side, not to the focus");
    }

    #[test]
    fn copy_to_the_other_pane_lands_in_its_folder_and_move_removes_the_source() {
        let (mut rt, work) = split_with_dst_on_the_left();
        rt.state.run_command("pane.swap"); // focus the pane showing `work`
        pick(&mut rt, &["a.txt"]);
        rt.state.run_command("pane.copy_other");
        idle(&mut rt);
        assert!(work.join("dst").join("a.txt").exists());
        assert!(work.join("a.txt").exists());
        pick(&mut rt, &["b.txt"]);
        rt.state.run_command("pane.move_other");
        idle(&mut rt);
        assert!(work.join("dst").join("b.txt").exists());
        assert!(!work.join("b.txt").exists());
    }

    #[test]
    fn the_chooser_entry_is_reachable_wherever_the_menu_opens() {
        let (mut rt, _work) = ops_runtime();
        for y in (0..640).step_by(40) {
            for x in [10.0f32, 500.0, 990.0] {
                pick(&mut rt, &["a.txt"]);
                rt.state.open_menu(
                    x,
                    y as f32,
                    trailmix_explorer::menu::Target::Entry(entry_id(&rt, "a.txt")),
                );
                {
                    let m = rt.state.menu.as_mut().unwrap();
                    m.apps.clear();
                    m.chooser = true;
                    m.sub_open = true;
                }
                rt.invalidate();
                rt.frame(1.0 / 60.0);
                let (cx, cy) = rt
                    .find("menu-choose")
                    .unwrap_or_else(|| panic!("no chooser entry at {x},{y}"));
                assert!(
                    (0.0..=1000.0).contains(&cx) && (0.0..=640.0).contains(&cy),
                    "off screen at {x},{y}: {cx},{cy}"
                );
                rt.state.close_menu();
            }
        }
    }

    #[test]
    fn disk_analyzer_opens_as_pane_with_trash_button_and_preserves_state_on_switch() {
        let (mut rt, work) = ops_runtime();
        let child_path = work.join("a.txt");
        let graph = diskanalyzer::DiskGraph {
            nodes: vec![
                diskanalyzer::DiskGraphNode {
                    id: 0,
                    parent: None,
                    name: "work".into(),
                    path: work.clone(),
                    size: 100,
                    files: 1,
                    dirs: 0,
                    is_dir: true,
                    children: vec![1],
                },
                diskanalyzer::DiskGraphNode {
                    id: 1,
                    parent: Some(0),
                    name: "a.txt".into(),
                    path: child_path,
                    size: 100,
                    files: 1,
                    dirs: 0,
                    is_dir: false,
                    children: vec![],
                },
            ],
            root: 0,
        };
        let da1_id = 1;
        let da2_id = 2;
        let other_root = work.join("dst");
        let mut expanded = std::collections::HashSet::new();
        expanded.insert(0);
        rt.state
            .disk_analyzers
            .push(diskanalyzer::DiskAnalyzerState {
                id: da1_id,
                root: work.clone(),
                graph: Some(graph),
                focused: 0,
                expanded,
                ..Default::default()
            });
        rt.state
            .disk_analyzers
            .push(diskanalyzer::DiskAnalyzerState {
                id: da2_id,
                root: other_root.clone(),
                ..Default::default()
            });
        rt.state.next_disk_analyzer_id = 3;
        rt.state.show_pane(app::ActivePane::DiskAnalyzer(da1_id));
        rt.invalidate();
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.active_pane, app::ActivePane::DiskAnalyzer(da1_id));
        assert!(rt.find("disk-analyzer-pane").is_some());
        assert!(rt.find("disk-analyzer-layer").is_none());
        assert!(rt.find("da-del-0").is_none());
        assert!(rt.find("da-del-1").is_some());
        assert!(rt.find("pane-disk-analyzer-1").is_some());
        assert!(rt.find("pane-disk-analyzer-2").is_some());

        // Re-opening an already-open root switches straight to its tab without duplicating it.
        rt.state.open_disk_analyzer(other_root);
        assert_eq!(rt.state.disk_analyzers.len(), 2);
        assert_eq!(rt.state.active_pane, app::ActivePane::DiskAnalyzer(da2_id));

        // Switching back to Files keeps both Disk Analyzer tabs open with their graphs intact.
        rt.state.show_pane(app::ActivePane::Files);
        assert_eq!(rt.state.active_pane, app::ActivePane::Files);
        assert_eq!(rt.state.disk_analyzers.len(), 2);
        assert!(
            rt.state
                .disk_analyzer_by_id(da1_id)
                .unwrap()
                .graph
                .is_some()
        );

        // Closing one tab switches to the remaining tab; closing the last returns to Files.
        rt.state.show_pane(app::ActivePane::DiskAnalyzer(da2_id));
        rt.state.close_disk_analyzer(da2_id);
        assert_eq!(rt.state.disk_analyzers.len(), 1);
        assert_eq!(rt.state.active_pane, app::ActivePane::DiskAnalyzer(da1_id));
        rt.state.close_disk_analyzer(da1_id);
        assert!(rt.state.disk_analyzers.is_empty());
        assert_eq!(rt.state.active_pane, app::ActivePane::Files);
    }

    #[test]
    fn plugin_ui_opens_as_pane_and_closes_back_to_files() {
        let (mut rt, _work) = ops_runtime();
        rt.state.plugin_ui = plugins::PluginUiState {
            open: true,
            plugin_id: "demo".into(),
            title: "Demo Plugin".into(),
            subtitle: Some("Pane test".into()),
            body: vec![],
        };
        rt.state.show_pane(app::ActivePane::PluginUi);
        rt.invalidate();
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.active_pane, app::ActivePane::PluginUi);
        assert!(rt.find("plugin-ui-pane").is_some());

        rt.state.close_plugin_ui();
        assert!(!rt.state.plugin_ui.open);
        assert_eq!(rt.state.active_pane, app::ActivePane::Files);
    }

    #[test]
    fn tab_bar_visibility_and_webview_bounds() {
        let (mut rt, _work) = ops_runtime();

        rt.state.settings.tab_bar_visibility = "always".into();
        assert!(view::tab_bar_shown(&rt.state));

        rt.state.settings.tab_bar_visibility = "hidden".into();
        assert!(!view::tab_bar_shown(&rt.state));

        rt.state.settings.tab_bar_visibility = "multiple".into();
        let expected_single = rt.state.explorer.tabs().len() > 1 || rt.state.has_web_plugin();
        assert_eq!(view::tab_bar_shown(&rt.state), expected_single);
        rt.state
            .disk_analyzers
            .push(diskanalyzer::DiskAnalyzerState {
                id: 1,
                ..Default::default()
            });
        assert!(view::tab_bar_shown(&rt.state));

        // Toggling via view.tab_bar flips between hidden and always.
        rt.state.settings.tab_bar_visibility = "always".into();
        assert!(rt.state.run_command("view.tab_bar"));
        assert_eq!(rt.state.settings.tab_bar_visibility, "hidden");
        assert!(rt.state.run_command("view.tab_bar"));
        assert_eq!(rt.state.settings.tab_bar_visibility, "always");

        let win = (1000.0, 640.0);
        let top = view::webview_bounds_for(win, "top", true, "normal");
        assert_eq!((top.x, top.y, top.width, top.height), (0, 78, 1000, 536));

        let bottom = view::webview_bounds_for(win, "bottom", true, "normal");
        assert_eq!(
            (bottom.x, bottom.y, bottom.width, bottom.height),
            (0, 38, 1000, 536)
        );

        let left = view::webview_bounds_for(win, "left", true, "normal");
        assert_eq!(
            (left.x, left.y, left.width, left.height),
            (184, 38, 816, 576)
        );

        let right = view::webview_bounds_for(win, "right", true, "normal");
        assert_eq!(
            (right.x, right.y, right.width, right.height),
            (0, 38, 816, 576)
        );

        let hidden = view::webview_bounds_for(win, "left", false, "normal");
        assert_eq!(
            (hidden.x, hidden.y, hidden.width, hidden.height),
            (0, 38, 1000, 576)
        );
    }

    #[test]
    fn recents_record_only_final_operation_folder_respect_limit_and_pin() {
        let (mut rt, work) = ops_runtime();
        let nested = work.join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("doc.txt");
        std::fs::write(&file, "hello").unwrap();

        // Navigating through folders never records Recents.
        rt.state.dispatch(Command::Navigate(nested.clone()));
        assert!(rt.state.recents.is_empty());

        // Opening a directory never records Recents.
        rt.state
            .run(trailmix_explorer::Effect::Open(nested.clone()));
        assert!(rt.state.recents.is_empty());

        // Properties on a directory alone never records Recents.
        rt.state
            .run(trailmix_explorer::Effect::Properties(vec![nested.clone()]));
        rt.state.props = None;
        assert!(rt.state.recents.is_empty());

        // Stopping to perform an operation on a file records its containing folder.
        rt.state.run(trailmix_explorer::Effect::Rename {
            path: file,
            new_name: "doc2.txt".into(),
        });
        assert_eq!(rt.state.recents, vec![nested.clone()]);

        // Custom entry count limits and truncates Recents; 0 turns recording off.
        let other = work.join("dst");
        rt.state.record_recent(&other);
        assert_eq!(rt.state.recents, vec![other.clone(), nested.clone()]);
        rt.state.step_recents_limit(-7); // 8 -> 1
        assert_eq!(rt.state.settings.recents_limit, 1);
        assert_eq!(rt.state.recents, vec![other.clone()]);
        rt.state.step_recents_limit(-1); // 1 -> 0 (Off)
        assert!(rt.state.recents.is_empty());
        rt.state.record_recent(&nested);
        assert!(rt.state.recents.is_empty());

        // Re-enable, render in sidebar, and pin from Recents into Pinned without duplication.
        rt.state.step_recents_limit(5);
        rt.state.record_recent(&nested);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("recent-0").is_some());
        click(&mut rt, "recent-0-pin");
        assert!(rt.state.settings.favorites.contains(&nested));
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("recent-0").is_none());
        assert!(rt.find("pin-0").is_some());

        // Unpin brings it back to Recents; remove and clear persist to session.toml.
        rt.state.unpin(&nested);
        rt.state.remove_recent(&nested);
        assert!(rt.state.recents.is_empty());
        rt.state.record_recent(&nested);
        assert!(rt.state.run_command("recents.clear"));
        assert!(rt.state.recents.is_empty());
    }

    #[test]
    fn file_watcher_settings_log_dedup_and_notices() {
        let (mut rt, work) = ops_runtime();
        let file = work.join("notes.txt");
        let ev = trailmix_watch::FileEvent {
            kind: trailmix_watch::ChangeKind::Modified,
            path: file.clone(),
        };
        rt.state.on_file_event(ev.clone());
        assert_eq!(rt.state.watch_log.len(), 1);
        assert_eq!(rt.state.info.as_deref(), Some("Modified: notes.txt"));

        // Duplicate consecutive event is ignored.
        rt.state.on_file_event(ev);
        assert_eq!(rt.state.watch_log.len(), 1);

        // Toggle recursive watch folder and verify Settings section renders.
        rt.state.toggle_watch_folder(work.clone());
        assert_eq!(rt.state.settings.watch_folders, vec![work.clone()]);
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "settings-sec-watcher");
        assert!(rt.find("watch-notify-on").is_some());
        assert!(rt.find("watch-ev-0").is_some());

        // Clear activity and unwatch folder.
        click(&mut rt, "watch-log-clear");
        assert!(rt.state.watch_log.is_empty());
        rt.state.toggle_watch_folder(work);
        assert!(rt.state.settings.watch_folders.is_empty());
    }

    #[test]
    fn global_hotkey_records_resets_and_clears_in_settings() {
        let (mut rt, _w) = ops_runtime();
        assert_eq!(rt.state.settings.global_hotkey, "Ctrl+Alt+E");
        rt.state.open_settings();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        click(&mut rt, "settings-sec-startup");
        assert!(rt.find("global-hotkey-record").is_some());

        click(&mut rt, "global-hotkey-record");
        assert!(rt.state.record_key(&KeyEvent {
            key: Key::Text("t".into()),
            mods: rune::Mods {
                ctrl: true,
                alt: true,
                ..Default::default()
            },
        }));
        assert_eq!(rt.state.settings.global_hotkey, "Mod+Alt+T");

        click(&mut rt, "global-hotkey-clear");
        assert!(rt.state.settings.global_hotkey.is_empty());

        click(&mut rt, "global-hotkey-reset");
        assert_eq!(rt.state.settings.global_hotkey, "Ctrl+Alt+E");
    }

    #[test]
    fn startup_working_set_trim_fires_once_after_settle_and_cancels_on_background() {
        let (mut rt, _w) = ops_runtime();
        rt.state.settings.check_updates = false;
        rt.state.settings.perf_overlay = true;
        rt.state.perf_last_at = 1.0;

        let mut tx = Tx::default();
        assert_eq!(rt.state.startup_trim_at, None);

        // Poll 1: not scheduled yet.
        let _ = poll(&mut rt.state, 0.0, &mut tx);
        assert_eq!(rt.state.startup_trim_at, None);

        // Poll 2: schedules one-shot trim 3 seconds after startup settles.
        let _ = poll(&mut rt.state, 0.25, &mut tx);
        assert_eq!(rt.state.startup_trim_at, Some(3.25));

        // Before deadline: stays armed.
        let _ = poll(&mut rt.state, 1.5, &mut tx);
        assert_eq!(rt.state.startup_trim_at, Some(3.25));

        // At deadline: fires once, clears itself, and forces Perf HUD refresh.
        let _ = poll(&mut rt.state, 3.25, &mut tx);
        assert_eq!(rt.state.startup_trim_at, None);
        assert_eq!(rt.state.perf_last_at, 3.25);

        // Subsequent polls never re-arm it.
        let _ = poll(&mut rt.state, 10.0, &mut tx);
        assert_eq!(rt.state.startup_trim_at, None);

        // Entering background before the deadline cancels the pending timer.
        rt.state.startup_trim_at = Some(99.0);
        rt.state.enter_background();
        assert_eq!(rt.state.startup_trim_at, None);
    }

    #[test]
    fn handle_key_blocks_file_keys_on_non_files_panes_and_modals_and_quick_look_works_after_typeahead()
     {
        let (mut rt, work) = ops_runtime();
        let a_id = trailmix_core::EntryId::of(&work.join("a.txt"));
        rt.state.dispatch(Command::Select(Select::Only(a_id)));

        // Type-ahead once, then expire the buffer timestamp: Space must open Quick Look!
        assert!(rt.state.type_ahead("a"));
        rt.state.type_buf.1 = Some(std::time::Instant::now() - std::time::Duration::from_secs(5));
        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: rune::Mods::default(),
        };
        assert!(handle_key(&mut rt.state, &space));
        assert!(
            rt.state.quick_look,
            "Space should open Quick Look once type-ahead expired"
        );
        rt.state.quick_look = false;

        // While viewing Disk Analyzer or a modal dialog, Delete must NOT trash hidden Files items.
        let del = KeyEvent {
            key: Key::Delete,
            mods: rune::Mods::default(),
        };
        rt.state.active_pane = app::ActivePane::DiskAnalyzer(99);
        assert!(!handle_key(&mut rt.state, &del));
        idle(&mut rt);
        assert!(
            work.join("a.txt").exists(),
            "Delete leaked into hidden Files tab"
        );

        rt.state.active_pane = app::ActivePane::Files;
        rt.state.open_whats_new();
        assert!(!handle_key(&mut rt.state, &del));
        idle(&mut rt);
        assert!(
            work.join("a.txt").exists(),
            "Delete leaked through What's New dialog"
        );
    }

    #[test]
    fn disk_analyzer_stale_delete_and_scan_ids_are_ignored_after_rescan() {
        let (mut rt, work) = ops_runtime();
        let graph = diskanalyzer::DiskGraph {
            nodes: vec![
                diskanalyzer::DiskGraphNode {
                    id: 0,
                    parent: None,
                    name: "work".into(),
                    path: work.clone(),
                    size: 100,
                    files: 1,
                    dirs: 0,
                    is_dir: true,
                    children: vec![1],
                },
                diskanalyzer::DiskGraphNode {
                    id: 1,
                    parent: Some(0),
                    name: "a.txt".into(),
                    path: work.join("a.txt"),
                    size: 100,
                    files: 1,
                    dirs: 0,
                    is_dir: false,
                    children: vec![],
                },
            ],
            root: 0,
        };
        rt.state
            .disk_analyzers
            .push(diskanalyzer::DiskAnalyzerState {
                id: 7,
                scan_id: 2,
                root: work.clone(),
                scanning: false,
                graph: Some(graph.clone()),
                ..Default::default()
            });
        // Stale delete from scan_id=1 with out-of-bounds node_id=999 must not panic or mutate.
        rt.state
            .on_disk_delete_done(7, 1, work.clone(), 999, Ok(()));
        assert_eq!(
            rt.state
                .disk_analyzer_by_id(7)
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .len(),
            2
        );

        // Stale scan_done from scan_id=1 while scan_id=2 is scanning must not clear scanning flag.
        rt.state.disk_analyzer_mut(7).unwrap().scanning = true;
        rt.state.on_disk_scan_done(7, 1, work, graph);
        assert!(rt.state.disk_analyzer_by_id(7).unwrap().scanning);
    }

    #[test]
    fn background_cycle_cancels_dupes_and_poll_wakes_on_open_path() {
        let (mut rt, work) = ops_runtime();
        rt.state.settings.check_updates = false;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        rt.state.open_dupes();
        if let Some(d) = rt.state.dupes.as_mut() {
            d.cancel = cancel.clone();
        }
        rt.state.enter_background();
        assert!(
            cancel.load(std::sync::atomic::Ordering::Relaxed),
            "dupes worker cancelled"
        );
        assert!(rt.state.in_background);

        // Opening an external path while in background must wake inside `poll()` and return true.
        rt.state.open_external_path(&work);
        assert!(!rt.state.in_background);
        assert_eq!(rt.state.active_pane, app::ActivePane::Files);
    }

    #[test]
    fn preview_invalidates_on_refresh_and_metadata_change() {
        let (mut rt, work) = ops_runtime();
        let a = work.join("a.txt");
        let a_id = trailmix_core::EntryId::of(&a);
        rt.state.settings.show_preview = true;
        rt.state.dispatch(Command::Select(Select::Only(a_id)));
        assert!(rt.state.sync_preview());
        let tok1 = rt.state.preview.as_ref().unwrap().token;

        // Refresh invalidates preview so updated file content is re-read.
        rt.state.dispatch(Command::Refresh);
        assert!(rt.state.preview.is_none());
        assert!(rt.state.sync_preview());
        let tok2 = rt.state.preview.as_ref().unwrap().token;
        assert!(tok2 > tok1);

        // Changing file size on disk and re-listing updates stamp and triggers a fresh preview.
        std::fs::write(&a, "updated longer content").unwrap();
        rt.state.show_sync(work);
        rt.state.dispatch(Command::Select(Select::Only(a_id)));
        assert!(rt.state.sync_preview());
        assert!(rt.state.preview.as_ref().unwrap().token > tok2);
    }
}
