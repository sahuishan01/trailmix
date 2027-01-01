//! The command registry: every action the app can perform has a stable id, a title and
//! default shortcuts. Shortcuts, the command palette, the settings screen and (later)
//! plugins all go through this one table, so they can never disagree.
//!
//! This crate knows nothing about the GUI: keys are plain strings like `Mod+Shift+N`.

use std::collections::BTreeMap;
use std::fmt;

mod fuzzy;
pub use fuzzy::{Match, fuzzy};

/// A key combination. `Mod` is Cmd on macOS and Ctrl elsewhere.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chord {
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    /// Lowercase: a single character, or a name such as `enter`, `f2`, `pagedown`.
    pub key: String,
}

const NAMED: &[&str] = &[
    "enter",
    "backspace",
    "delete",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
    "tab",
    "escape",
    "space",
    "contextmenu",
];

impl Chord {
    pub fn new(primary: bool, shift: bool, alt: bool, key: &str) -> Chord {
        Chord {
            primary,
            shift,
            alt,
            key: key.to_lowercase(),
        }
    }

    /// Accepts `Mod+Shift+N`, `ctrl+n`, `Cmd+,`, `F2`, `Alt+Left` (any case, any order).
    pub fn parse(src: &str) -> Result<Chord, String> {
        let mut c = Chord {
            primary: false,
            shift: false,
            alt: false,
            key: String::new(),
        };
        // Split on '+' but let a trailing "+" key through ("Mod++").
        let mut parts: Vec<&str> = src.split('+').collect();
        if src.ends_with('+') && parts.len() >= 2 {
            parts.pop();
            parts.pop();
            parts.push("+");
        }
        for part in parts {
            let p = part.trim();
            match p.to_lowercase().as_str() {
                "" => return Err(format!("`{src}` has an empty part")),
                "mod" | "ctrl" | "control" | "cmd" | "command" | "meta" => c.primary = true,
                "shift" => c.shift = true,
                "alt" | "option" => c.alt = true,
                k => {
                    if !c.key.is_empty() {
                        return Err(format!("`{src}` has more than one key"));
                    }
                    let k = if k == "menu" { "contextmenu" } else { k };
                    let valid = k.chars().count() == 1
                        || NAMED.contains(&k)
                        || (k.starts_with('f')
                            && k[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)));
                    if !valid {
                        return Err(format!("`{p}` is not a key I know"));
                    }
                    c.key = k.to_string();
                }
            }
        }
        if c.key.is_empty() {
            return Err(format!("`{src}` has no key"));
        }
        Ok(c)
    }

    /// Text to show people. `mac` picks Cmd/Option wording.
    pub fn display(&self, mac: bool) -> String {
        let mut out = Vec::new();
        if self.primary {
            out.push(if mac { "Cmd" } else { "Ctrl" }.to_string());
        }
        if self.alt {
            out.push(if mac { "Option" } else { "Alt" }.to_string());
        }
        if self.shift {
            out.push("Shift".to_string());
        }
        out.push(pretty_key(&self.key));
        out.join("+")
    }

    /// The portable spelling stored in settings.
    pub fn to_config(&self) -> String {
        let mut out = Vec::new();
        if self.primary {
            out.push("Mod".to_string());
        }
        if self.alt {
            out.push("Alt".to_string());
        }
        if self.shift {
            out.push("Shift".to_string());
        }
        out.push(pretty_key(&self.key));
        out.join("+")
    }
}

fn pretty_key(k: &str) -> String {
    match k {
        "contextmenu" => "Menu".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        _ if k.starts_with('f') && k.len() > 1 => k.to_uppercase(),
        _ => {
            let mut cs = k.chars();
            match cs.next() {
                Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
                None => String::new(),
            }
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display(false))
    }
}

/// One built-in command.
#[derive(Clone, Copy, Debug)]
pub struct CommandInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static [&'static str],
}

macro_rules! cmds {
    ($(($id:expr, $title:expr, [$($k:expr),*])),* $(,)?) => {
        pub const BUILTIN: &[CommandInfo] = &[$(CommandInfo { id: $id, title: $title, keys: &[$($k),*] }),*];
    };
}

cmds! {
    ("nav.back", "Go back", ["Alt+Left"]),
    ("nav.forward", "Go forward", ["Alt+Right"]),
    ("nav.up", "Go to parent folder", ["Backspace", "Alt+Up"]),
    ("nav.refresh", "Refresh", ["Mod+R", "F5"]),
    ("theme.edit", "Edit theme colours", []),
    ("nav.connect", "Connect to server (smb://, sftp://, \\\\host\\share)", []),
    ("nav.address", "Edit address", ["Mod+L"]),
    ("tab.new", "New tab", ["Mod+T"]),
    ("tab.close", "Close tab", ["Mod+W"]),
    ("tab.reopen", "Reopen closed tab", ["Mod+Shift+T"]),
    ("tab.pin", "Pin or unpin tab", ["Alt+Shift+P"]),
    ("app.whats_new", "What's new in this version", []),
    ("tab.next", "Next tab", ["Mod+Tab"]),
    ("tab.prev", "Previous tab", ["Mod+Shift+Tab"]),
    ("file.open", "Open", ["Enter"]),
    ("file.open_new_tab", "Open in new tab", []),
    ("file.copy", "Copy", ["Mod+C"]),
    ("file.cut", "Cut", ["Mod+X"]),
    ("file.paste", "Paste", ["Mod+V"]),
    ("file.copy_path", "Copy as path", ["Mod+Shift+C"]),
    ("file.rename", "Rename", ["F2"]),
    ("file.bulk_rename", "Rename selection…", ["Shift+F2"]),
    ("file.trash", "Move to trash", ["Delete"]),
    ("file.new_folder", "New folder", ["Mod+Shift+N"]),
    ("file.new_file", "New file", ["Mod+Alt+N"]),
    ("file.compress", "Compress to ZIP", []),
    ("file.extract", "Extract here", []),
    ("file.properties", "Properties", ["Alt+Enter"]),
    ("file.checksum", "Show SHA-256 checksum", []),
    ("view.quick_look", "Quick look at the selection", []),
    ("plugin.install", "Install plugin from the selected file", []),
    ("edit.undo", "Undo", ["Mod+Z"]),
    ("edit.redo", "Redo", ["Mod+Shift+Z", "Mod+Y"]),
    ("edit.select_all", "Select all", ["Mod+A"]),
    ("view.hidden", "Show or hide hidden files", ["Mod+H"]),
    ("view.sort_name", "Sort by name", []),
    ("view.sort_size", "Sort by size", []),
    ("view.sort_modified", "Sort by date modified", []),
    ("app.check_updates", "Check for updates", []),
    ("app.install_update", "Install the available update", []),
    ("tools.duplicates", "Find duplicate files in this folder", []),
    ("tag.red", "Label: Red", ["Alt+1"]),
    ("tag.orange", "Label: Orange", ["Alt+2"]),
    ("tag.yellow", "Label: Yellow", ["Alt+3"]),
    ("tag.green", "Label: Green", ["Alt+4"]),
    ("tag.blue", "Label: Blue", ["Alt+5"]),
    ("tag.purple", "Label: Purple", ["Alt+6"]),
    ("tag.gray", "Label: Gray", ["Alt+7"]),
    ("workspace.save", "Save workspace (the open tabs)", []),
    ("tag.clear", "Label: Remove", ["Alt+0"]),
    ("filter.red", "Show only red labels", []),
    ("filter.orange", "Show only orange labels", []),
    ("filter.yellow", "Show only yellow labels", []),
    ("filter.green", "Show only green labels", []),
    ("filter.blue", "Show only blue labels", []),
    ("filter.purple", "Show only purple labels", []),
    ("filter.gray", "Show only gray labels", []),
    ("filter.clear", "Show all (clear label filter)", []),
    ("view.grid", "Switch between list and thumbnail grid", ["Alt+G"]),
    ("view.preview", "Show or hide the preview pane", ["Alt+P"]),
    ("view.sidebar", "Show or hide the sidebar", ["Mod+B"]),
    ("view.tab_bar", "Show or hide the tab bar", []),
    ("recents.clear", "Clear recent folders", []),
    ("view.glass", "Glass effect: on or off", []),
    ("view.split", "Split view: toggle second pane", ["F3"]),
    ("pane.swap", "Switch to the other pane", ["F4"]),
    ("pane.copy_other", "Copy to the other pane", ["Mod+Alt+C"]),
    ("pane.move_other", "Move to the other pane", ["Mod+Alt+M"]),
    ("view.group_next", "Group by: next choice", []),
    ("view.group_none", "Group by: nothing", []),
    ("view.group_kind", "Group by: type", []),
    ("view.group_modified", "Group by: date modified", []),
    ("view.group_size", "Group by: size", []),
    ("view.group_name", "Group by: name", []),
    ("view.reset_folder", "Reset this folder's sorting and grouping", []),
    ("view.theme", "Switch between light and dark theme", []),
    ("menu.context", "Open context menu", ["Shift+F10", "ContextMenu"]),
    ("search.focus", "Search in this folder", ["Mod+F"]),
    ("palette.open", "Command palette", ["Mod+Shift+P"]),
    ("settings.open", "Settings", ["Mod+,"]),
    ("app.quit", "Quit Trailmix", []),
}

/// A command added by something other than the app itself (a plugin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraCommand {
    pub id: String,
    pub title: String,
    pub keys: Vec<String>,
    /// Where the command also appears in the right-click menu: `file`, `folder`, `any` (a file
    /// or folder) or `background` (empty space). `None`: palette and shortcuts only.
    pub menu: Option<String>,
    /// When a shortcut may run it: `selection` (something selected), `file`, `folder`. Otherwise
    /// the key is left for the app, so the plugin is only woken when it can do something.
    pub when: Option<String>,
}

/// Shortcuts: defaults with the user's changes on top.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    by_chord: BTreeMap<Chord, String>,
    by_id: BTreeMap<String, Vec<Chord>>,
    /// Problems found while building, for the settings screen to show.
    pub problems: Vec<String>,
}

impl Keymap {
    /// `overrides` maps a command id to the list of chords replacing its defaults;
    /// an empty list removes all shortcuts for it. Unknown ids are reported and ignored.
    pub fn build(overrides: &BTreeMap<String, Vec<String>>, extra: &[ExtraCommand]) -> Keymap {
        let mut km = Keymap::default();
        let mut want: Vec<(String, Vec<String>)> = BUILTIN
            .iter()
            .map(|c| {
                (
                    c.id.to_string(),
                    c.keys.iter().map(|s| s.to_string()).collect(),
                )
            })
            .collect();
        want.extend(extra.iter().map(|e| (e.id.clone(), e.keys.clone())));
        for id in overrides.keys() {
            if !want.iter().any(|(w, _)| w == id) {
                km.problems
                    .push(format!("Shortcut for unknown command `{id}` ignored"));
            }
        }
        // Defaults first so a user's choice wins over a default that happens to clash.
        for (id, keys) in &want {
            if overrides.contains_key(id) {
                continue;
            }
            for k in keys {
                km.add(id, k, false);
            }
        }
        for (id, _) in &want {
            if let Some(user) = overrides.get(id) {
                for k in user {
                    km.add(id, k, true);
                }
                km.by_id.entry(id.clone()).or_default();
            }
        }
        km
    }

    fn add(&mut self, id: &str, src: &str, user: bool) {
        match Chord::parse(src) {
            Ok(ch) => {
                if let Some(old) = self.by_chord.get(&ch).cloned()
                    && old != id
                {
                    if user {
                        // The user's choice takes the chord from the other command.
                        if let Some(v) = self.by_id.get_mut(&old) {
                            v.retain(|c| c != &ch);
                        }
                    } else {
                        self.problems
                            .push(format!("{} is used by both `{old}` and `{id}`", ch));
                        return;
                    }
                }
                let list = self.by_id.entry(id.to_string()).or_default();
                if !list.contains(&ch) {
                    list.push(ch.clone());
                }
                self.by_chord.insert(ch, id.to_string());
            }
            Err(e) => self.problems.push(format!("Shortcut for `{id}`: {e}")),
        }
    }

    pub fn lookup(&self, chord: &Chord) -> Option<&str> {
        self.by_chord.get(chord).map(String::as_str)
    }

    pub fn chords_for(&self, id: &str) -> &[Chord] {
        self.by_id.get(id).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Changes `overrides` so `id` is bound to exactly `chords`. Returns the id that lost the
/// chord, if one was taken from another command.
pub fn rebind(
    overrides: &mut BTreeMap<String, Vec<String>>,
    extra: &[ExtraCommand],
    id: &str,
    chord: &Chord,
) -> Option<String> {
    let before = Keymap::build(overrides, extra);
    let taken_from = before
        .lookup(chord)
        .filter(|o| *o != id)
        .map(str::to_string);
    // Remove the stolen chord from any other overridden command so `Keymap::build`
    // (which iterates `BUILTIN` order) cannot give it back.
    for (other_id, chords) in overrides.iter_mut() {
        if other_id != id {
            chords.retain(|s| Chord::parse(s).ok().as_ref() != Some(chord));
        }
    }
    overrides.insert(id.to_string(), vec![chord.to_config()]);
    taken_from
}

/// Puts `id` back to its default shortcuts.
pub fn reset(overrides: &mut BTreeMap<String, Vec<String>>, id: &str) {
    overrides.remove(id);
}

/// Removes every shortcut from `id`.
pub fn unbind(overrides: &mut BTreeMap<String, Vec<String>>, id: &str) {
    overrides.insert(id.to_string(), Vec::new());
}

#[cfg(test)]
mod tests;
