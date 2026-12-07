//! How each folder is sorted and grouped: the global defaults from Settings, unless the user
//! changed it in that folder, which is remembered for that folder only.

use crate::app::App;
use std::path::Path;
use trailmix_core::group::GroupBy;
use trailmix_core::{SortDir, SortKey, SortSpec};
use trailmix_explorer::Command;

type View = (SortSpec, GroupBy);

impl App {
    fn folder_views_file(&self) -> std::path::PathBuf {
        self.config_path.with_file_name("folder_views.toml")
    }

    /// The defaults from Settings.
    pub fn global_view(&self) -> View {
        let sort = SortSpec {
            key: SortKey::from_id(&self.settings.default_sort).unwrap_or(SortKey::Name),
            dir: if self.settings.default_sort_desc {
                SortDir::Desc
            } else {
                SortDir::Asc
            },
        };
        let group = GroupBy::from_id(&self.settings.default_group).unwrap_or_default();
        (sort, group)
    }

    /// What a folder shows: its own choices, over the defaults.
    pub fn view_for(&self, folder: &Path) -> View {
        let (mut sort, mut group) = self.global_view();
        if let Some(v) = self.folder_views.get(folder) {
            if let Some((key, desc)) = &v.sort
                && let Some(k) = SortKey::from_id(key)
            {
                sort = SortSpec {
                    key: k,
                    dir: if *desc { SortDir::Desc } else { SortDir::Asc },
                };
            }
            if let Some(g) = v.group.as_deref().and_then(GroupBy::from_id) {
                group = g;
            }
        }
        (sort, group)
    }

    /// Gives every tab the view of the folder it now shows. Cheap when nothing moved.
    pub fn sync_views(&mut self) {
        let tabs: Vec<_> = self
            .explorer
            .tabs()
            .iter()
            .map(|t| (t.id, t.path().to_path_buf()))
            .collect();
        for (id, path) in tabs {
            if self.view_applied.get(&id) == Some(&path) {
                continue;
            }
            let (sort, group) = self.view_for(&path);
            self.explorer.set_view(id, sort, group);
            let folded = self
                .folder_views
                .get(&path)
                .map(|v| v.collapsed.iter().cloned().collect())
                .unwrap_or_default();
            self.explorer.set_collapsed(id, folded);
            self.view_applied.insert(id, path);
        }
        let live: Vec<_> = self.explorer.tabs().iter().map(|t| t.id).collect();
        self.view_applied.retain(|id, _| live.contains(id));
    }

    /// A sort or group the user just chose in the active folder belongs to that folder.
    pub(crate) fn remember_view_change(&mut self, cmd: &Command) {
        let t = self.explorer.active();
        let (folder, id) = (t.path().to_path_buf(), t.id);
        let (global_sort, global_group) = self.global_view();
        match cmd {
            Command::SortBy(_) => {
                let now = t.sort;
                let own = (now != global_sort)
                    .then(|| (now.key.id().to_string(), now.dir == SortDir::Desc));
                self.folder_views.set_sort(&folder, own);
            }
            Command::SetGroup(_) => {
                let now = t.group;
                let own = (now != global_group).then(|| now.id().to_string());
                self.folder_views.set_group(&folder, own);
                // Folded headings belong to the old grouping.
                self.folder_views.set_collapsed(&folder, vec![]);
            }
            Command::ToggleGroup(_) => {
                let folded = t.collapsed_groups();
                self.folder_views.set_collapsed(&folder, folded);
            }
            _ => return,
        }
        self.view_applied.insert(id, folder);
        let _ = self.folder_views.save(&self.folder_views_file());
    }

    /// How a folder shows its files: its own choice, over the global default.
    pub fn grid_for(&self, folder: &Path) -> bool {
        let own = self
            .folder_views
            .get(folder)
            .and_then(|v| v.mode.as_deref());
        own.unwrap_or(&self.settings.default_view) == "grid"
    }

    /// Flips list/grid for the active folder only.
    pub fn toggle_grid(&mut self) {
        let folder = self.explorer.active().path().to_path_buf();
        let now_grid = !self.grid_for(&folder);
        let own = (now_grid != (self.settings.default_view == "grid"))
            .then(|| if now_grid { "grid" } else { "list" }.to_string());
        self.folder_views.set_mode(&folder, own);
        let _ = self.folder_views.save(&self.folder_views_file());
    }

    pub fn set_default_view(&mut self, grid: bool) {
        self.settings.default_view = if grid { "grid" } else { "list" }.into();
        self.save_settings();
    }

    /// Back to the defaults for the active folder.
    pub fn reset_folder_view(&mut self) {
        let folder = self.explorer.active().path().to_path_buf();
        self.folder_views.clear(&folder);
        let _ = self.folder_views.save(&self.folder_views_file());
        self.view_applied.clear();
        self.sync_views();
    }

    /// The global sort; folders without their own choice follow it at once.
    pub fn set_default_sort(&mut self, key: SortKey, desc: bool) {
        self.settings.default_sort = key.id().to_string();
        self.settings.default_sort_desc = desc;
        self.save_settings();
        self.view_applied.clear();
        self.sync_views();
    }

    pub fn set_default_group(&mut self, group: GroupBy) {
        self.settings.default_group = group.id().to_string();
        self.save_settings();
        self.view_applied.clear();
        self.sync_views();
    }
}
