//! Opening files: with the default app, with a chosen app, or with the OS "choose an app" dialog.
//!
//! Programs are always started directly with an argument list, never through a shell, so a file
//! name can never be interpreted as a command.
//!
//! Support differs by platform, and the app asks `capabilities()` rather than guessing:
//! - Linux: lists the applications registered for the file's type (desktop entries) and runs one.
//! - Windows: the system's "Open with" dialog.
//! - macOS: a system app picker through `osascript`. (Not testable by the developers yet.)

mod desktop;

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub use desktop::{AppEntry, candidates_in, exec_argv, parse_desktop, parse_mimeinfo};

pub struct Capabilities {
    /// Whether `candidates` can list apps for a file.
    pub list_apps: bool,
    /// Whether `open_with_dialog` shows a system chooser.
    pub chooser: bool,
}

pub fn capabilities() -> Capabilities {
    Capabilities {
        list_apps: cfg!(all(unix, not(target_os = "macos"))),
        chooser: cfg!(any(windows, target_os = "macos")),
    }
}

/// Opens `path` with the application the OS has registered for it.
pub fn open_default(path: &Path) -> io::Result<()> {
    opener::open(path).map_err(|e| io::Error::other(e.to_string()))
}

/// Applications registered for `path`'s type, best matches first. Empty where unsupported.
pub fn candidates(path: &Path) -> Vec<AppEntry> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        candidates_in(path, &desktop::data_dirs())
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = path;
        Vec::new()
    }
}

/// Runs the application `app_id` (an `AppEntry::id`) on `path`.
pub fn open_with(path: &Path, app_id: &str) -> io::Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let argv = desktop::resolve_argv(&desktop::data_dirs(), app_id, path)?;
        spawn_detached(&argv)
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = (path, app_id);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "choosing a listed app is not supported on this platform",
        ))
    }
}

/// Shows the operating system's "Open with" chooser for `path`.
pub fn open_with_dialog(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut c = Command::new("rundll32.exe");
        c.arg("shell32.dll,OpenAs_RunDLL").arg(path);
        spawn_command(c)
    }
    #[cfg(target_os = "macos")]
    {
        // The path travels as a script argument and is quoted by AppleScript itself.
        let script = [
            "on run argv",
            "set appFile to choose file of type {\"com.apple.application-bundle\"} with prompt \"Open with:\" default location (POSIX file \"/Applications\" as alias)",
            "do shell script \"open -a \" & quoted form of POSIX path of appFile & \" \" & quoted form of (item 1 of argv)",
            "end run",
        ];
        let mut c = Command::new("osascript");
        for line in script {
            c.arg("-e").arg(line);
        }
        c.arg(path);
        spawn_command(c)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this platform has no system app chooser",
        ))
    }
}

#[allow(dead_code)]
fn spawn_detached(argv: &[String]) -> io::Result<()> {
    let (prog, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let mut c = Command::new(prog);
    c.args(args);
    spawn_command(c)
}

#[allow(dead_code)]
fn spawn_command(mut c: Command) -> io::Result<()> {
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = c.spawn()?;
    // Reap the child in the background so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
