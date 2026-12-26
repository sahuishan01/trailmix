//! Colour labels: set on the selection from the palette or Alt+1…7 (Alt+0 clears), drawn as a
//! dot beside the name. They follow renames and moves made in the app.

use crate::app::App;
use rune::color::{self, Color};
use rune::{El, el};
use std::path::Path;
use trailmix_core::ops::Undo;
use trailmix_settings::tags::COLOURS;

pub fn colour(id: &str) -> Color {
    let hex = match id {
        "red" => "#e5604d",
        "orange" => "#e98a3a",
        "yellow" => "#d9b82f",
        "green" => "#2fb67c",
        "blue" => "#4f8cf0",
        "purple" => "#a86cf0",
        _ => "#8b919c",
    };
    color::hex(hex).unwrap_or(Color::TRANSPARENT)
}

/// The label dot for a path, or nothing.
pub fn dot(s: &App, path: &Path, size: f32) -> Option<El> {
    s.tags
        .get(path)
        .map(|c| el().size(size, size).radius(size / 2.0).fill(colour(c)))
}

impl App {
    fn tags_file(&self) -> std::path::PathBuf {
        self.config_path.with_file_name("tags.toml")
    }

    pub fn load_tags(&mut self) {
        self.tags = trailmix_settings::tags::Tags::load(&self.tags_file());
    }

    /// Labels what is selected (or the focused item), or clears the label for `None`.
    pub fn set_label(&mut self, colour: Option<&str>) {
        let paths = self.explorer.active().selected_paths();
        if paths.is_empty() {
            self.notice = Some("Select something to label first".into());
            return;
        }
        for p in &paths {
            self.tags.set(p, colour);
        }
        let _ = self.tags.save(&self.tags_file());
        if let Some(c) = self.label_filter.clone() {
            self.run_filter_command(&format!("filter.{c}"));
        }
    }

    /// `tag.red` … `tag.gray`, `tag.clear`.
    pub fn run_tag_command(&mut self, id: &str) -> bool {
        match id.strip_prefix("tag.") {
            Some("clear") => self.set_label(None),
            Some(c) if COLOURS.contains(&c) => self.set_label(Some(c)),
            _ => return false,
        }
        true
    }

    /// `filter.<colour>` lists only the labelled items of that colour; `filter.clear` lists all.
    pub fn run_filter_command(&mut self, id: &str) -> bool {
        let only = match id.strip_prefix("filter.") {
            Some("clear") => None,
            Some(c) if COLOURS.contains(&c) => Some(
                self.explorer
                    .active()
                    .all_paths()
                    .into_iter()
                    .filter(|p| self.tags.get(p) == Some(c))
                    .collect(),
            ),
            _ => return false,
        };
        self.label_filter = id
            .strip_prefix("filter.")
            .filter(|c| *c != "clear")
            .map(String::from);
        self.dispatch(trailmix_explorer::Command::SetOnly(only));
        true
    }

    /// Labels follow items that this job renamed or moved.
    pub(crate) fn follow_moves(&mut self, undos: &[Undo]) {
        if self.tags.is_empty() {
            return;
        }
        for u in undos {
            match u {
                Undo::MoveBack { from, to } => self.tags.moved(to, from),
                Undo::RenameBack(pairs) => {
                    for (from, to) in pairs {
                        self.tags.moved(to, from);
                    }
                }
                _ => {}
            }
        }
        let _ = self.tags.save(&self.tags_file());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_moves_updates_tags_for_moves_and_bulk_renames() {
        let d = std::env::temp_dir().join(format!("trailmix-demo-tags-{}", std::process::id()));
        let mut app = App::new(d.clone(), trailmix_settings::Settings::default());
        app.config_path = d.join("settings.toml");
        let old = d.join("a.txt");
        let moved = d.join("b.txt");
        let final_p = d.join("c.txt");
        app.tags.set(&old, Some("blue"));
        app.follow_moves(&[Undo::MoveBack {
            from: moved.clone(),
            to: old.clone(),
        }]);
        assert_eq!(app.tags.get(&moved), Some("blue"));
        app.follow_moves(&[Undo::RenameBack(vec![(final_p.clone(), moved.clone())])]);
        assert_eq!(app.tags.get(&final_p), Some("blue"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
