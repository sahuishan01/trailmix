//! Named workspaces: a saved set of tabs (and split and pins) that can be opened again later.
//! A missing or broken file just means no workspaces.

use crate::session::Session;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Most workspaces kept.
const MAX: usize = 40;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    pub session: Session,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    pub items: Vec<Workspace>,
}

impl Workspaces {
    pub fn load(path: &Path) -> Workspaces {
        let mut w: Workspaces = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        w.items.truncate(MAX);
        for i in &mut w.items {
            i.session = i.session.clone().sane();
        }
        w
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(
            &tmp,
            toml::to_string_pretty(self).expect("workspaces serialize"),
        )?;
        std::fs::rename(&tmp, path)
    }

    /// Adds a workspace under `name`, made unique (`name (2)`); the oldest go past the limit.
    /// Returns the name used.
    pub fn add(&mut self, name: &str, session: Session) -> String {
        let mut used = name.to_string();
        let mut n = 2;
        while self.items.iter().any(|w| w.name == used) {
            used = format!("{name} ({n})");
            n += 1;
        }
        self.items.push(Workspace {
            name: used.clone(),
            session,
        });
        if self.items.len() > MAX {
            self.items.remove(0);
        }
        used
    }

    pub fn remove(&mut self, index: usize) -> Option<Workspace> {
        (index < self.items.len()).then(|| self.items.remove(index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_unique_and_the_file_round_trips() {
        let mut w = Workspaces::default();
        assert_eq!(w.add("Work", Session::default()), "Work");
        assert_eq!(w.add("Work", Session::default()), "Work (2)");
        let dir = std::env::temp_dir().join(format!("tm-ws-{}", std::process::id()));
        let f = dir.join("workspaces.toml");
        w.save(&f).unwrap();
        assert_eq!(Workspaces::load(&f).items.len(), 2);
        assert!(Workspaces::load(&dir.join("missing.toml")).items.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
