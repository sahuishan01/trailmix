//! Freedesktop desktop entries and the mime cache: which apps handle a file type, and how to
//! launch one. Pure parsing, so it is tested on every platform.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// The desktop file id, such as `org.gnome.TextEditor.desktop`.
    pub id: String,
    pub name: String,
}

/// Application directories to search, user first, as the XDG spec orders them.
#[allow(dead_code)]
pub(crate) fn data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    v.extend(home);
    let dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let dirs = if dirs.is_empty() {
        "/usr/local/share:/usr/share".to_string()
    } else {
        dirs
    };
    v.extend(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    v
}

/// Desktop ids registered for `mime` in a `mimeinfo.cache` (`type/sub=a.desktop;b.desktop;`).
pub fn parse_mimeinfo(content: &str, mime: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(m, _)| *m == mime)
        .flat_map(|(_, ids)| ids.split(';').filter(|s| !s.is_empty()).map(String::from))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Desktop {
    pub name: String,
    pub exec: String,
}

/// Reads the `[Desktop Entry]` group. `None` for entries that should not be offered: not an
/// application, hidden, terminal-only, or missing a name or command.
pub fn parse_desktop(content: &str) -> Option<Desktop> {
    let (mut in_main, mut name, mut exec) = (false, None, None);
    let (mut kind_ok, mut hidden, mut terminal) = (true, false, false);
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "Name" => name = Some(v.trim().to_string()),
            "Exec" => exec = Some(v.trim().to_string()),
            "Type" => kind_ok = v.trim() == "Application",
            "NoDisplay" | "Hidden" => hidden |= v.trim() == "true",
            "Terminal" => terminal = v.trim() == "true",
            _ => {}
        }
    }
    if !kind_ok || hidden || terminal {
        return None;
    }
    Some(Desktop {
        name: name.filter(|n| !n.is_empty())?,
        exec: exec.filter(|e| !e.is_empty())?,
    })
}

/// Splits an `Exec` line into arguments (double quotes and backslash escapes, per the spec) and
/// substitutes the field codes: `%f %F %u %U` become `path`, `%%` becomes `%`, others vanish.
pub fn exec_argv(exec: &str, path: &Path) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let (mut cur, mut in_quote, mut have) = (String::new(), false, false);
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quote = !in_quote;
                have = true;
            }
            '\\' if in_quote => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
                have = true;
            }
            ' ' | '\t' if !in_quote => {
                if have {
                    args.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            _ => {
                cur.push(c);
                have = true;
            }
        }
    }
    if have {
        args.push(cur);
    }
    let path = path.to_string_lossy();
    args.into_iter()
        .filter_map(|a| {
            // A field code that is a whole argument is replaced; embedded ones are substituted.
            let mut out = String::new();
            let mut it = a.chars();
            while let Some(c) = it.next() {
                if c != '%' {
                    out.push(c);
                    continue;
                }
                match it.next() {
                    Some('f' | 'F' | 'u' | 'U') => out.push_str(&path),
                    Some('%') => out.push('%'),
                    _ => {}
                }
            }
            (!out.is_empty() || a.is_empty()).then_some(out)
        })
        .collect()
}

fn mime_of(path: &Path) -> Option<String> {
    mime_guess::from_path(path)
        .first()
        .map(|m| m.essence_str().to_string())
}

fn read_desktop(dirs: &[PathBuf], id: &str) -> Option<Desktop> {
    // Ids come from our own lists, but never let one escape the applications folders.
    if id.contains('/') || id.contains("..") || !id.ends_with(".desktop") {
        return None;
    }
    dirs.iter()
        .find_map(|d| fs::read_to_string(d.join("applications").join(id)).ok())
        .as_deref()
        .and_then(parse_desktop)
}

/// Apps for `path`'s type found under `data_dirs`, de-duplicated, in the order the caches list them.
pub fn candidates_in(path: &Path, data_dirs: &[PathBuf]) -> Vec<AppEntry> {
    let Some(mime) = mime_of(path) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for d in data_dirs {
        let Ok(cache) = fs::read_to_string(d.join("applications/mimeinfo.cache")) else {
            continue;
        };
        for id in parse_mimeinfo(&cache, &mime) {
            if seen.insert(id.clone())
                && let Some(app) = read_desktop(data_dirs, &id)
            {
                out.push(AppEntry { id, name: app.name });
            }
        }
    }
    out
}

#[allow(dead_code)]
pub(crate) fn resolve_argv(
    data_dirs: &[PathBuf],
    id: &str,
    path: &Path,
) -> io::Result<Vec<String>> {
    let app = read_desktop(data_dirs, id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no application `{id}`")))?;
    Ok(exec_argv(&app.exec, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mimeinfo_lines_are_matched_exactly() {
        let cache = "[MIME Cache]\ntext/plain=gedit.desktop;vim.desktop;\ntext/plain-extra=nope.desktop;\nimage/png=eog.desktop;\n";
        assert_eq!(
            parse_mimeinfo(cache, "text/plain"),
            ["gedit.desktop", "vim.desktop"]
        );
        assert_eq!(parse_mimeinfo(cache, "image/png"), ["eog.desktop"]);
        assert!(parse_mimeinfo(cache, "video/mp4").is_empty());
    }

    #[test]
    fn desktop_entries_are_filtered() {
        let ok = "[Desktop Entry]\nType=Application\nName=Editor\nName[de]=Texteditor\nExec=editor %U\n[Desktop Action new]\nName=New window\nExec=editor --new\n";
        assert_eq!(
            parse_desktop(ok),
            Some(Desktop {
                name: "Editor".into(),
                exec: "editor %U".into()
            })
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nType=Application\nName=T\nExec=t\nTerminal=true\n"),
            None
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nType=Application\nName=T\nExec=t\nNoDisplay=true\n"),
            None
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nType=Link\nName=T\nExec=t\n"),
            None
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nType=Application\nExec=t\n"),
            None
        );
    }

    #[test]
    fn exec_lines_are_split_without_a_shell() {
        let p = Path::new("/tmp/my file; rm -rf ~.txt");
        assert_eq!(
            exec_argv("editor %f", p),
            ["editor", "/tmp/my file; rm -rf ~.txt"],
            "the path stays one argument"
        );
        assert_eq!(
            exec_argv(r#"/opt/my app/run --flag "two words" %U"#, p),
            [
                "/opt/my",
                "app/run",
                "--flag",
                "two words",
                "/tmp/my file; rm -rf ~.txt"
            ]
        );
        assert_eq!(
            exec_argv(r#""/opt/my app/run" --x=%f %i %c"#, p),
            ["/opt/my app/run", "--x=/tmp/my file; rm -rf ~.txt"]
        );
        assert_eq!(exec_argv("echo 100%%", p), ["echo", "100%"]);
        assert_eq!(
            exec_argv(r#"sh -c "echo \"hi\"" "#, p),
            ["sh", "-c", "echo \"hi\""]
        );
    }

    #[test]
    fn candidates_come_from_the_cache_and_skip_missing_or_hidden_apps() {
        let root = std::env::temp_dir().join(format!("trailmix-open-{}", std::process::id()));
        let apps = root.join("applications");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&apps).unwrap();
        fs::write(
            apps.join("mimeinfo.cache"),
            "text/plain=edit.desktop;gone.desktop;term.desktop;edit.desktop;\n",
        )
        .unwrap();
        fs::write(
            apps.join("edit.desktop"),
            "[Desktop Entry]\nType=Application\nName=Edit\nExec=edit %f\n",
        )
        .unwrap();
        fs::write(
            apps.join("term.desktop"),
            "[Desktop Entry]\nType=Application\nName=Term\nExec=vim %f\nTerminal=true\n",
        )
        .unwrap();
        let found = candidates_in(Path::new("/x/notes.txt"), std::slice::from_ref(&root));
        assert_eq!(
            found,
            [AppEntry {
                id: "edit.desktop".into(),
                name: "Edit".into()
            }]
        );
        assert!(candidates_in(Path::new("/x/noextension"), std::slice::from_ref(&root)).is_empty());
        assert!(
            resolve_argv(
                std::slice::from_ref(&root),
                "../etc/passwd",
                Path::new("/x")
            )
            .is_err(),
            "ids cannot escape"
        );
        assert_eq!(
            resolve_argv(
                std::slice::from_ref(&root),
                "edit.desktop",
                Path::new("/x/notes.txt")
            )
            .unwrap(),
            ["edit", "/x/notes.txt"]
        );
    }
}
