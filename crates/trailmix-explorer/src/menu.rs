//! The right-click menu as data: which items appear, which are enabled, and what each does.
//! The app only draws it and runs the action, so the rules are testable here.

use crate::{Command, Effect, EntryId, EntryKind, Explorer, Select, is_zip_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    OpenInNewTab,
    /// Opens a submenu of apps; the app fills it in.
    OpenWith,
    Cut,
    Copy,
    CopyPath,
    Paste,
    Rename,
    Trash,
    NewFolder,
    NewFile,
    SelectAll,
    Compress,
    Extract,
    Properties,
    Refresh,
    /// Adds the folder to the sidebar; the app owns the list, so it handles this itself.
    Pin,
    /// Opens the label choices; the app owns the palette.
    Label,
    /// A plugin's menu item: an index into the app's list for this menu.
    Plugin(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Separator,
    Action {
        action: MenuAction,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
        danger: bool,
    },
}

impl MenuItem {
    fn act(
        action: MenuAction,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
    ) -> MenuItem {
        MenuItem::Action {
            action,
            label,
            shortcut,
            enabled,
            danger: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Entry(EntryId),
    Background,
}

impl Explorer {
    /// Builds the menu for a right-click. Right-clicking an unselected entry selects just that
    /// entry first, as every file manager does; right-clicking inside the selection keeps it.
    pub fn context_menu(&mut self, target: Target) -> Vec<MenuItem> {
        use MenuAction::*;
        let can_paste = self.clipboard.is_some();
        match target {
            Target::Background => {
                self.update(Command::Select(Select::Clear));
                vec![
                    MenuItem::act(NewFolder, "New folder", "Ctrl+Shift+N", true),
                    MenuItem::act(NewFile, "New file", "", true),
                    MenuItem::Separator,
                    MenuItem::act(Paste, "Paste", "Ctrl+V", can_paste),
                    MenuItem::act(SelectAll, "Select all", "Ctrl+A", true),
                    MenuItem::Separator,
                    MenuItem::act(Refresh, "Refresh", "Ctrl+R", true),
                    MenuItem::act(CopyPath, "Copy folder path", "", true),
                    MenuItem::act(Pin, "Pin to sidebar", "", true),
                    MenuItem::act(Properties, "Properties", "", true),
                ]
            }
            Target::Entry(id) => {
                if !self.active().selection.contains(&id) {
                    self.update(Command::Select(Select::Only(id)));
                } else if self.active().row_of(id).is_some() {
                    self.active_mut().focus = Some(id);
                }
                let t = self.active();
                let picked: Vec<_> = t
                    .visible()
                    .filter(|e| t.selection.contains(&e.id))
                    .collect();
                let one = picked.len() == 1;
                let one_dir = one && picked[0].kind == EntryKind::Dir;
                let one_file = one && picked[0].kind != EntryKind::Dir;
                let one_zip = one_file && is_zip_name(&picked[0].path);
                let danger = |action, label, shortcut| MenuItem::Action {
                    action,
                    label,
                    shortcut,
                    enabled: true,
                    danger: true,
                };
                vec![
                    MenuItem::act(Open, "Open", "Enter", one),
                    MenuItem::act(OpenInNewTab, "Open in new tab", "", one_dir),
                    MenuItem::act(OpenWith, "Open with", "", one_file),
                    MenuItem::Separator,
                    MenuItem::act(Cut, "Cut", "Ctrl+X", true),
                    MenuItem::act(Copy, "Copy", "Ctrl+C", true),
                    MenuItem::act(CopyPath, "Copy as path", "", true),
                    MenuItem::act(Paste, "Paste", "Ctrl+V", can_paste),
                    MenuItem::Separator,
                    MenuItem::act(Rename, "Rename", "F2", !picked.is_empty()),
                    danger(Trash, "Delete", "Del"),
                    MenuItem::Separator,
                    MenuItem::act(Compress, "Compress to ZIP", "", true),
                    MenuItem::act(Extract, "Extract here", "", one_zip),
                    MenuItem::Separator,
                    MenuItem::act(Label, "Colour label…", "", !picked.is_empty()),
                    MenuItem::act(Pin, "Pin to sidebar", "", one_dir),
                    MenuItem::act(Properties, "Properties", "", true),
                ]
            }
        }
    }

    /// Runs a menu action. `OpenWith` is handled by the app, which owns the app list.
    pub fn menu_action(&mut self, action: MenuAction) -> Vec<Effect> {
        let cmd = match action {
            MenuAction::Open => Command::OpenFocused,
            MenuAction::OpenInNewTab => Command::OpenInNewTab,
            MenuAction::OpenWith | MenuAction::Pin | MenuAction::Label | MenuAction::Plugin(_) => {
                return vec![];
            }
            MenuAction::Cut => Command::Cut,
            MenuAction::Copy => Command::Copy,
            MenuAction::CopyPath => Command::CopyPath,
            MenuAction::Paste => Command::Paste,
            MenuAction::Rename => Command::BeginRename,
            MenuAction::Trash => Command::Trash,
            MenuAction::NewFolder => Command::NewFolder,
            MenuAction::NewFile => Command::NewFile,
            MenuAction::SelectAll => Command::Select(Select::All),
            MenuAction::Compress => Command::Compress,
            MenuAction::Extract => Command::Extract,
            MenuAction::Properties => Command::Properties,
            MenuAction::Refresh => Command::Refresh,
        };
        self.update(cmd)
    }
}
