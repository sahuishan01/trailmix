//! Per-folder overrides of how a folder is sorted and grouped. A folder with no entry here
//! uses the global defaults in `Settings`; an entry only holds what the user changed there.
//! Kept apart from settings because it grows as folders are visited. A missing or broken file
//! just means every folder uses the defaults.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Most folders remembered; the least recently changed are dropped past this.
const MAX_FOLDERS: usize = 2000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderView {
    /// `(sort key id, descending)` when the user chose a sort in this folder.
    pub sort: Option<(String, bool)>,
    /// Group id when the user chose grouping in this folder.
    pub group: Option<String>,
    /// `"list"` or `"grid"` when the user chose one in this folder.
    pub mode: Option<String>,
    /// Headings of the groups folded shut in this folder.
    pub collapsed: Vec<String>,
    /// Order of the last change, for dropping the oldest.
    pub stamp: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderViews {
    next_stamp: u64,
    folders: BTreeMap<String, FolderView>,
}

fn key(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

impl FolderViews {
    pub fn load(path: &Path) -> FolderViews {
        let mut fv: FolderViews = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str::<FolderViews>(&s).ok())
            .unwrap_or_default();
        let max_stamp = fv.folders.values().map(|v| v.stamp).max().unwrap_or(0);
        if fv.next_stamp < max_stamp {
            fv.next_stamp = max_stamp;
        }
        if fv.folders.len() > MAX_FOLDERS {
            let excess = fv.folders.len() - MAX_FOLDERS;
            let mut entries: Vec<(u64, String)> = fv
                .folders
                .iter()
                .map(|(k, v)| (v.stamp, k.clone()))
                .collect();
            entries.select_nth_unstable_by_key(excess - 1, |(stamp, _)| *stamp);
            for (_, k) in entries.into_iter().take(excess) {
                fv.folders.remove(&k);
            }
        }
        fv
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::write_atomic(
            path,
            &toml::to_string_pretty(self).expect("folder views serialize"),
        )
    }

    pub fn get(&self, folder: &Path) -> Option<&FolderView> {
        self.folders.get(&key(folder))
    }

    pub fn len(&self) -> usize {
        self.folders.len()
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    fn edit(&mut self, folder: &Path, f: impl FnOnce(&mut FolderView)) {
        self.next_stamp += 1;
        let stamp = self.next_stamp;
        let v = self.folders.entry(key(folder)).or_default();
        f(v);
        v.stamp = stamp;
        if v.sort.is_none() && v.group.is_none() && v.mode.is_none() && v.collapsed.is_empty() {
            self.folders.remove(&key(folder));
        }
        while self.folders.len() > MAX_FOLDERS {
            let oldest = self
                .folders
                .iter()
                .min_by_key(|(_, v)| v.stamp)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => self.folders.remove(&k),
                None => break,
            };
        }
    }

    pub fn set_sort(&mut self, folder: &Path, sort: Option<(String, bool)>) {
        self.edit(folder, |v| v.sort = sort);
    }

    pub fn set_group(&mut self, folder: &Path, group: Option<String>) {
        self.edit(folder, |v| v.group = group);
    }

    pub fn set_collapsed(&mut self, folder: &Path, mut collapsed: Vec<String>) {
        collapsed.sort();
        self.edit(folder, |v| v.collapsed = collapsed);
    }

    pub fn set_mode(&mut self, folder: &Path, mode: Option<String>) {
        self.edit(folder, |v| v.mode = mode);
    }

    /// Back to the global defaults for this folder.
    pub fn clear(&mut self, folder: &Path) {
        self.folders.remove(&key(folder));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_remembers_only_what_was_changed() {
        let mut v = FolderViews::default();
        let d = Path::new("/a/b");
        assert!(v.get(d).is_none());
        v.set_group(d, Some("kind".into()));
        assert_eq!(v.get(d).unwrap().group.as_deref(), Some("kind"));
        assert!(v.get(d).unwrap().sort.is_none());
        v.set_sort(d, Some(("size".into(), true)));
        assert_eq!(v.get(d).unwrap().sort, Some(("size".into(), true)));
        v.clear(d);
        assert!(v.is_empty());
    }

    #[test]
    fn folded_groups_are_remembered_per_folder() {
        let mut v = FolderViews::default();
        let d = Path::new("/a/b");
        v.set_collapsed(d, vec!["Images".into(), "Archives".into()]);
        assert_eq!(v.get(d).unwrap().collapsed, vec!["Archives", "Images"]);
        v.set_collapsed(d, vec![]);
        assert!(v.is_empty(), "nothing left to remember");
    }

    #[test]
    fn dropping_both_choices_forgets_the_folder() {
        let mut v = FolderViews::default();
        let d = Path::new("/x");
        v.set_group(d, Some("kind".into()));
        v.set_group(d, None);
        assert!(v.is_empty());
    }

    #[test]
    fn the_oldest_are_dropped_past_the_cap() {
        let mut v = FolderViews::default();
        for i in 0..(MAX_FOLDERS + 5) {
            v.set_group(Path::new(&format!("/f{i}")), Some("kind".into()));
        }
        assert_eq!(v.len(), MAX_FOLDERS);
        assert!(v.get(Path::new("/f0")).is_none());
        assert!(
            v.get(Path::new(&format!("/f{}", MAX_FOLDERS + 4)))
                .is_some()
        );
    }

    #[test]
    fn round_trips_through_a_file_and_survives_garbage() {
        let dir = std::env::temp_dir().join(format!("tm-views-{}", std::process::id()));
        let f = dir.join("folder_views.toml");
        let mut v = FolderViews::default();
        v.set_sort(Path::new("/p"), Some(("modified".into(), false)));
        v.save(&f).unwrap();
        assert_eq!(FolderViews::load(&f), v);
        std::fs::write(&f, "not toml {{{").unwrap();
        assert!(FolderViews::load(&f).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_raises_next_stamp_above_existing_entries() {
        let dir = std::env::temp_dir().join(format!("tm-views-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("folder_views.toml");
        std::fs::write(
            &f,
            "next_stamp = 0\n[folders.\"/old\"]\ngroup = \"kind\"\nstamp = 500\n",
        )
        .unwrap();
        let mut v = FolderViews::load(&f);
        v.set_group(Path::new("/new"), Some("name".into()));
        assert!(v.get(Path::new("/new")).unwrap().stamp > 500);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_evicts_oldest_entries_above_max_folders() {
        let dir = std::env::temp_dir().join(format!("tm-views-evict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("folder_views.toml");
        let mut toml = String::from("next_stamp = 0\n");
        let total = MAX_FOLDERS + 20;
        for i in 1..=total {
            toml.push_str(&format!(
                "[folders.\"/d{i}\"]\ngroup = \"kind\"\nstamp = {i}\n"
            ));
        }
        std::fs::write(&f, toml).unwrap();
        let v = FolderViews::load(&f);
        assert_eq!(v.len(), MAX_FOLDERS);
        assert!(v.get(Path::new("/d1")).is_none());
        assert!(v.get(Path::new(&format!("/d{total}"))).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
