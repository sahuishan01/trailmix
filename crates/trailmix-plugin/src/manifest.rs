//! `plugin.toml`: what a plugin is and what it asks for. Reading it never touches the wasm.

use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use trailmix_commands::{Chord, ExtraCommand};

pub const API_VERSION: u32 = 1;
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_COMMANDS: usize = 20;

/// Names a plugin may ask for. Anything else is an error, so a typo is never a silent "no".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Show a message in the status bar.
    Notify,
    /// Put text on the clipboard.
    Clipboard,
    /// Ask the app to open a folder.
    Navigate,
    /// Receive the paths of the selected items.
    Selection,
    /// Receive the path of the open folder.
    Cwd,
    /// Fill list columns: receive the paths of the files shown, in batches.
    Columns,
    /// Open and control a host-managed, sandboxed native WebView pane.
    Webview,
    /// Read file and folder sizes (no file contents).
    FsStats,
    /// Render a declarative custom UI modal inside Trailmix.
    Ui,
}

impl Permission {
    pub const ALL: [(&'static str, Permission); 9] = [
        ("notify", Permission::Notify),
        ("clipboard", Permission::Clipboard),
        ("navigate", Permission::Navigate),
        ("selection", Permission::Selection),
        ("cwd", Permission::Cwd),
        ("columns", Permission::Columns),
        ("webview", Permission::Webview),
        ("fs_stats", Permission::FsStats),
        ("ui", Permission::Ui),
    ];

    pub fn parse(s: &str) -> Option<Permission> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, p)| *p)
    }

    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, p)| *p == self)
            .map(|(n, _)| *n)
            .unwrap_or("?")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    id: String,
    name: String,
    version: String,
    api_version: u32,
    entry: String,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    commands: Vec<RawCommand>,
    #[serde(default)]
    columns: Vec<RawColumn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawColumn {
    id: String,
    title: String,
    #[serde(default)]
    width: Option<f32>,
    #[serde(default)]
    right: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    id: String,
    title: String,
    #[serde(default)]
    keys: Vec<String>,
    /// `file`, `folder`, `any` or `background`: also list the command in the right-click menu.
    #[serde(default)]
    menu: Option<String>,
    #[serde(default)]
    when: Option<String>,
}

/// A list column a plugin fills in.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// `<plugin id>.<name>`.
    pub id: String,
    pub title: String,
    pub width: f32,
    pub right: bool,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Relative path of the wasm file inside the plugin's folder.
    pub entry: PathBuf,
    pub permissions: Vec<Permission>,
    pub commands: Vec<ExtraCommand>,
    pub columns: Vec<Column>,
}

impl Manifest {
    pub fn has(&self, p: Permission) -> bool {
        self.permissions.contains(&p)
    }

    pub fn parse(src: &str) -> Result<Manifest, String> {
        let raw: Raw = toml::from_str(src).map_err(|e| format!("plugin.toml: {e}"))?;
        validate_id(&raw.id)?;
        if raw.api_version != API_VERSION {
            return Err(format!(
                "needs plugin API {} but this app speaks {API_VERSION}",
                raw.api_version
            ));
        }
        if raw.name.trim().is_empty() || raw.name.chars().count() > 60 {
            return Err("`name` must be 1-60 characters".into());
        }
        let entry = safe_relative(&raw.entry)?;
        let mut permissions = Vec::new();
        for p in &raw.permissions {
            let perm = Permission::parse(p).ok_or_else(|| format!("unknown permission `{p}`"))?;
            if !permissions.contains(&perm) {
                permissions.push(perm);
            }
        }
        if raw.commands.len() > MAX_COMMANDS {
            return Err(format!("more than {MAX_COMMANDS} commands"));
        }
        let prefix = format!("{}.", raw.id);
        let mut commands: Vec<ExtraCommand> = Vec::new();
        for c in raw.commands {
            if !c.id.starts_with(&prefix) || c.id.len() == prefix.len() {
                return Err(format!("command `{}` must start with `{prefix}`", c.id));
            }
            if !c.id.chars().all(|ch| {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '-' | '_')
            }) {
                return Err(format!(
                    "command id `{}` may only use a-z, 0-9, `.`, `-`, `_`",
                    c.id
                ));
            }
            if commands.iter().any(|o| o.id == c.id) {
                return Err(format!("command `{}` is listed twice", c.id));
            }
            if c.title.trim().is_empty() || c.title.chars().count() > 80 {
                return Err(format!(
                    "command `{}` needs a title of 1-80 characters",
                    c.id
                ));
            }
            if c.keys.len() > 3 {
                return Err(format!("command `{}` has more than 3 shortcuts", c.id));
            }
            for k in &c.keys {
                Chord::parse(k).map_err(|e| format!("command `{}`: {e}", c.id))?;
            }
            if let Some(on) = &c.menu
                && !matches!(on.as_str(), "file" | "folder" | "any" | "background")
            {
                return Err(format!(
                    "command `{}`: `menu` must be file, folder, any or background",
                    c.id
                ));
            }
            if let Some(w) = &c.when
                && !matches!(w.as_str(), "selection" | "file" | "folder")
            {
                return Err(format!(
                    "command `{}`: `when` must be selection, file or folder",
                    c.id
                ));
            }
            commands.push(ExtraCommand {
                id: c.id,
                title: c.title,
                keys: c.keys,
                menu: c.menu,
                when: c.when,
            });
        }
        let columns = parse_columns(&raw.id, raw.columns, &permissions)?;
        Ok(Manifest {
            id: raw.id,
            name: raw.name,
            version: raw.version,
            entry,
            permissions,
            commands,
            columns,
        })
    }
}

/// Namespaces the app's own commands use; a plugin may not take them.
fn reserved(id: &str) -> bool {
    trailmix_commands::BUILTIN
        .iter()
        .any(|c| c.id.split('.').next() == Some(id))
}

fn validate_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-');
    if !ok {
        return Err("`id` must be 1-40 characters of a-z, 0-9 and `-`".into());
    }
    if reserved(id) {
        return Err(format!("`{id}` is reserved for built-in commands"));
    }
    Ok(())
}

/// A path that stays inside the plugin folder by construction: relative, no `..`, no drive.
fn safe_relative(p: &str) -> Result<PathBuf, String> {
    let path = Path::new(p);
    if p.is_empty() || path.is_absolute() || p.starts_with(['/', '\\']) {
        return Err("`entry` must be a relative path".into());
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            _ => return Err("`entry` must not contain `..` or a drive".into()),
        }
    }
    if out.as_os_str().is_empty() || p.contains('\\') && !cfg!(windows) {
        return Err("`entry` is not a usable path".into());
    }
    Ok(out)
}

const MAX_COLUMNS: usize = 4;

fn parse_columns(
    plugin: &str,
    raw: Vec<RawColumn>,
    permissions: &[Permission],
) -> Result<Vec<Column>, String> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if !permissions.contains(&Permission::Columns) {
        return Err("`[[columns]]` needs the `columns` permission".into());
    }
    if raw.len() > MAX_COLUMNS {
        return Err(format!("more than {MAX_COLUMNS} columns"));
    }
    let prefix = format!("{plugin}.");
    let mut out: Vec<Column> = Vec::new();
    for c in raw {
        if !c.id.starts_with(&prefix)
            || c.id.len() == prefix.len()
            || !c.id.chars().all(|ch| {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '-' | '_')
            })
        {
            return Err(format!(
                "column `{}` must start with `{prefix}` and use a-z, 0-9, `.`, `-`, `_`",
                c.id
            ));
        }
        if out.iter().any(|o| o.id == c.id) {
            return Err(format!("column `{}` is listed twice", c.id));
        }
        if c.title.trim().is_empty() || c.title.chars().count() > 24 {
            return Err(format!(
                "column `{}` needs a title of 1-24 characters",
                c.id
            ));
        }
        out.push(Column {
            id: c.id,
            title: c.title,
            width: c
                .width
                .filter(|w| w.is_finite())
                .unwrap_or(110.0)
                .clamp(48.0, 400.0),
            right: c.right,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_column_width_falls_back_to_default() {
        let src = r#"
id = "demo"
name = "Demo"
version = "1.0"
api_version = 1
entry = "p.wasm"
permissions = ["columns"]
[[columns]]
id = "demo.c"
title = "Col"
width = nan
"#;
        let m = Manifest::parse(src).unwrap();
        assert_eq!(m.columns[0].width, 110.0);
    }
}
