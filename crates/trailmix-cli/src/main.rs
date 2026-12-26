//! `tm`: open Trailmix from a terminal.
//!
//! ```text
//! tm              open the current folder
//! tm <path>...    open each folder (or the folder holding a file, with it selected)
//! tm --help       this help
//! ```
//!
//! If Trailmix is already running the path opens in a new tab of that window; otherwise the
//! app is started. `tm` never runs anything from the paths it is given.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const HELP: &str = "tm - open Trailmix from a terminal

Usage:
  tm [PATH]...    open folders (a file opens its folder with the file selected)
  tm              open the current folder
  tm --help       show this help
  tm --version    show the version

If Trailmix is already running, paths open as new tabs in that window.";

/// Where Trailmix keeps its settings and the running-instance record (matches the app).
fn config_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("TRAILMIX_CONFIG") {
        return PathBuf::from(p)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir)
        .join("trailmix")
}

/// The app binary: next to `tm` when installed together, otherwise found on PATH.
fn app_binary() -> PathBuf {
    let name = if cfg!(windows) {
        "trailmix.exe"
    } else {
        "trailmix"
    };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(name)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// What to do for the given arguments.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Help,
    Version,
    Open(Vec<PathBuf>),
    Error(String),
}

fn plan(args: &[String], cwd: &Path) -> Plan {
    let mut paths = Vec::new();
    let mut after_sep = false;
    for a in args {
        if !after_sep {
            if a == "--" {
                after_sep = true;
                continue;
            }
            if a == "-h" || a == "--help" {
                return Plan::Help;
            }
            if a == "-V" || a == "--version" {
                return Plan::Version;
            }
            if a.starts_with('-') {
                return Plan::Error(format!("unknown option `{a}` (try `tm --help`)"));
            }
        }
        paths.push(a);
    }
    if paths.is_empty() {
        return Plan::Open(vec![cwd.to_path_buf()]);
    }
    let mut out = Vec::new();
    for p in paths {
        let full = cwd.join(p); // an absolute `p` replaces `cwd`
        match std::fs::canonicalize(&full) {
            Ok(c) => out.push(c),
            Err(_) => return Plan::Error(format!("{p}: no such file or folder")),
        }
    }
    Plan::Open(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match plan(&args, &cwd) {
        Plan::Help => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Plan::Version => {
            println!("tm {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Plan::Error(e) => {
            eprintln!("tm: {e}");
            ExitCode::from(2)
        }
        Plan::Open(paths) => open(&paths),
    }
}

fn open(paths: &[PathBuf]) -> ExitCode {
    let dir = config_dir();
    // Running already: send every path, and we're done.
    if trailmix_instance::send(&dir, &paths[0]).is_ok() {
        for p in &paths[1..] {
            if let Err(e) = trailmix_instance::send(&dir, p) {
                eprintln!("tm: could not open {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }
    // Not running: start the app on the first path (detached), then hand it the rest.
    let started = Command::new(app_binary())
        .arg(&paths[0])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(e) = started {
        eprintln!("tm: could not start Trailmix: {e}");
        return ExitCode::FAILURE;
    }
    for p in &paths[1..] {
        // The new window needs a moment to start listening.
        let mut sent = false;
        for _ in 0..50 {
            if trailmix_instance::send(&dir, p).is_ok() {
                sent = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !sent {
            eprintln!(
                "tm: Trailmix did not start in time; {} not opened",
                p.display()
            );
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn no_arguments_open_the_current_folder() {
        let cwd = std::env::temp_dir();
        assert_eq!(plan(&[], &cwd), Plan::Open(vec![cwd]));
    }

    #[test]
    fn help_and_version_win_over_paths() {
        let cwd = std::env::temp_dir();
        assert_eq!(plan(&s(&["x", "--help"]), &cwd), Plan::Help);
        assert_eq!(plan(&s(&["-V"]), &cwd), Plan::Version);
    }

    #[test]
    fn relative_paths_resolve_against_the_working_folder_and_must_exist() {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let d = base.join(format!("tm-cli-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let want = std::fs::canonicalize(d.join("sub")).unwrap();
        assert_eq!(plan(&s(&["sub"]), &d), Plan::Open(vec![want.clone()]));
        assert_eq!(plan(&s(&["./sub/../sub"]), &d), Plan::Open(vec![want]));
        assert!(matches!(plan(&s(&["nope"]), &d), Plan::Error(e) if e.contains("nope")));
    }

    #[test]
    fn unknown_options_are_an_error_and_double_dash_allows_odd_names() {
        let cwd = std::env::temp_dir();
        assert!(matches!(plan(&s(&["--wat"]), &cwd), Plan::Error(_)));
        assert!(
            matches!(plan(&s(&["--", "-odd-name-that-does-not-exist"]), &cwd), Plan::Error(e) if e.contains("no such file or folder"))
        );
        assert!(
            matches!(plan(&s(&["--", "--help"]), &cwd), Plan::Error(e) if e.contains("no such file or folder"))
        );
    }
}
