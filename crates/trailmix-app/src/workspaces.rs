//! Workspaces: save the open tabs under a name, open them again later from the palette
//! ("Workspace: …"), delete them ("Delete workspace: …").

use crate::app::App;
use trailmix_explorer::Explorer;
use trailmix_settings::workspaces::Workspaces;

impl App {
    fn workspaces_file(&self) -> std::path::PathBuf {
        self.config_path.with_file_name("workspaces.toml")
    }

    pub fn load_workspaces(&mut self) {
        self.workspaces = Workspaces::load(&self.workspaces_file());
    }

    /// Saves the current tabs, named after their folders.
    pub fn save_workspace(&mut self) {
        let snap = self.session_snapshot();
        let names: Vec<String> = snap
            .tabs
            .iter()
            .take(3)
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string())
            })
            .collect();
        let more = snap.tabs.len().saturating_sub(3);
        let mut name = names.join(" + ");
        if more > 0 {
            name.push_str(&format!(" +{more}"));
        }
        let used = self.workspaces.add(&name, snap);
        let _ = self.workspaces.save(&self.workspaces_file());
        self.info = Some(format!("Saved workspace “{used}”"));
    }

    /// Replaces the open tabs with a saved workspace's.
    pub fn open_workspace(&mut self, index: usize) {
        let Some(ws) = self.workspaces.items.get(index).cloned() else {
            return;
        };
        let s = ws.session;
        let alive: Vec<usize> = (0..s.tabs.len()).filter(|&i| s.tabs[i].is_dir()).collect();
        let Some(&first) = alive.first() else {
            self.notice = Some(format!("The folders of “{}” are gone", ws.name));
            return;
        };
        let (mut explorer, fx) =
            Explorer::new(s.tabs[first].clone(), self.settings.show_hidden_files);
        explorer.clipboard = self.explorer.clipboard.take();
        self.explorer = explorer;
        self.view_applied.clear();
        for e in fx {
            self.run(e);
        }
        let pos = |old: usize| alive.iter().position(|&i| i == old);
        if alive.len() > 1 {
            let rest: Vec<_> = alive[1..].iter().map(|&i| s.tabs[i].clone()).collect();
            for e in self.explorer.restore_tabs(
                &rest,
                pos(s.active).unwrap_or(0),
                s.partner.and_then(pos),
            ) {
                self.run(e);
            }
        }
        self.split_ratio = s.split_ratio;
        let pinned: Vec<usize> = s.pinned.iter().filter_map(|&i| pos(i)).collect();
        self.explorer.set_pinned(&pinned);
        self.show_pane(crate::app::ActivePane::Files);
        self.sync_watches();
        self.info = Some(format!("Opened workspace “{}”", ws.name));
    }

    pub fn delete_workspace(&mut self, index: usize) {
        if let Some(w) = self.workspaces.remove(index) {
            let _ = self.workspaces.save(&self.workspaces_file());
            self.info = Some(format!("Deleted workspace “{}”", w.name));
        }
    }

    /// `workspace.save`, `workspace.open.N`, `workspace.delete.N`.
    pub fn run_workspace_command(&mut self, id: &str) -> bool {
        let Some(rest) = id.strip_prefix("workspace.") else {
            return false;
        };
        if rest == "save" {
            self.save_workspace();
        } else if let Some(i) = rest.strip_prefix("open.").and_then(|n| n.parse().ok()) {
            self.open_workspace(i);
        } else if let Some(i) = rest.strip_prefix("delete.").and_then(|n| n.parse().ok()) {
            self.delete_workspace(i);
        } else {
            return false;
        }
        true
    }
}
