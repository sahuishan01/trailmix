//! Colour labels on files and folders, kept apart from settings in `tags.toml`. A label is one
//! of a small fixed set of colour ids; a path has at most one. A missing or broken file just
//! means nothing is labelled.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Most labelled paths kept; the extra ones are not saved.
const MAX_TAGS: usize = 20_000;

/// The colour ids, in the order the UI offers them.
pub const COLOURS: [&str; 7] = ["red", "orange", "yellow", "green", "blue", "purple", "gray"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tags {
    labels: BTreeMap<String, String>,
}

fn key(path: &Path) -> String {
    let mut s = path.to_string_lossy().into_owned();
    while s.len() > 1 && (s.ends_with('/') || s.ends_with('\\')) {
        // Keep drive roots like `C:\` / `C:/` intact.
        if s.len() == 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }
    if cfg!(windows) { s.to_lowercase() } else { s }
}

impl Tags {
    pub fn load(path: &Path) -> Tags {
        let mut t: Tags = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        t.labels.retain(|_, c| COLOURS.contains(&c.as_str()));
        t
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::write_atomic(path, &toml::to_string_pretty(self).expect("tags serialize"))
    }

    pub fn get(&self, path: &Path) -> Option<&str> {
        self.labels.get(&key(path)).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    /// Labels `path` with `colour`, or clears it for `None`. Unknown colours are ignored.
    pub fn set(&mut self, path: &Path, colour: Option<&str>) {
        match colour {
            Some(c) if COLOURS.contains(&c) => {
                if self.labels.len() < MAX_TAGS || self.labels.contains_key(&key(path)) {
                    self.labels.insert(key(path), c.to_string());
                }
            }
            Some(_) => {}
            None => {
                self.labels.remove(&key(path));
            }
        }
    }

    /// A renamed or moved item keeps its label (and so does what is inside a moved folder).
    pub fn moved(&mut self, from: &Path, to: &Path) {
        let (f, t) = (key(from), key(to));
        let f_has_sep = f.ends_with('/') || f.ends_with('\\');
        let t_has_sep = t.ends_with('/') || t.ends_with('\\');
        let inside = |k: &str| {
            k.strip_prefix(f.as_str())
                .is_some_and(|rest| f_has_sep || rest.starts_with('/') || rest.starts_with('\\'))
        };
        let hits: Vec<String> = self
            .labels
            .keys()
            .filter(|k| **k == f || inside(k))
            .cloned()
            .collect();
        for old in hits {
            if let Some(c) = self.labels.remove(&old) {
                let tail = &old[f.len()..];
                let next = if t_has_sep {
                    format!("{t}{}", tail.trim_start_matches(['/', '\\']))
                } else if f_has_sep && !tail.is_empty() && !tail.starts_with(['/', '\\']) {
                    let sep = if f.ends_with('\\') { '\\' } else { '/' };
                    format!("{t}{sep}{tail}")
                } else {
                    format!("{t}{tail}")
                };
                self.labels.insert(next, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_clear_and_unknown_colours() {
        let mut t = Tags::default();
        let p = Path::new("/a/b.txt");
        t.set(p, Some("red"));
        assert_eq!(t.get(p), Some("red"));
        t.set(p, Some("mauve"));
        assert_eq!(t.get(p), Some("red"), "unknown colours change nothing");
        t.set(p, None);
        assert!(t.is_empty());
    }

    #[test]
    fn labels_follow_renames_and_moved_folders() {
        let mut t = Tags::default();
        t.set(Path::new("/a/dir"), Some("blue"));
        t.set(Path::new("/a/dir/x.txt"), Some("green"));
        t.set(Path::new("/a/direct"), Some("red"));
        t.moved(Path::new("/a/dir"), Path::new("/b/dir2"));
        assert_eq!(t.get(Path::new("/b/dir2")), Some("blue"));
        assert_eq!(t.get(Path::new("/b/dir2/x.txt")), Some("green"));
        assert_eq!(
            t.get(Path::new("/a/direct")),
            Some("red"),
            "a sibling prefix is not moved"
        );
        assert!(t.get(Path::new("/a/dir")).is_none());
    }

    #[test]
    fn moved_handles_trailing_slashes() {
        let mut t = Tags::default();
        t.set(Path::new("/a/dir"), Some("blue"));
        t.set(Path::new("/a/dir/x.txt"), Some("green"));
        t.moved(Path::new("/a/dir/"), Path::new("/b/dir2/"));
        assert_eq!(t.get(Path::new("/b/dir2")), Some("blue"));
        assert_eq!(t.get(Path::new("/b/dir2/x.txt")), Some("green"));
        assert!(t.get(Path::new("/a/dir/x.txt")).is_none());

        // Moving from a volume root `/` into a non-trailing-slash folder keeps the separator.
        let mut t2 = Tags::default();
        t2.set(Path::new("/foo.txt"), Some("red"));
        t2.moved(Path::new("/"), Path::new("/backup"));
        assert_eq!(t2.get(Path::new("/backup/foo.txt")), Some("red"));
    }

    #[test]
    fn round_trips_through_a_file() {
        let d = std::env::temp_dir().join(format!("trailmix-tags-{}", std::process::id()));
        let f = d.join("tags.toml");
        let mut t = Tags::default();
        t.set(Path::new("/q"), Some("purple"));
        t.save(&f).unwrap();
        assert_eq!(Tags::load(&f), t);
        let _ = std::fs::remove_dir_all(&d);
    }
}
