//! What the window looked like when it closed: size, tabs, split. Kept apart from settings
//! because it changes constantly and nothing here is a preference. A missing or broken file
//! just means a fresh start.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Window size in points.
    pub window: [f32; 2],
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    /// Index of the tab shown as the second pane, if split.
    pub partner: Option<usize>,
    /// Indices of pinned tabs.
    pub pinned: Vec<usize>,
    /// Share of the list area the left pane takes.
    pub split_ratio: f32,
    /// Saved WebView browser tab URLs (restored hibernated).
    pub web_tabs: Vec<String>,
    pub web_active: usize,
    /// Recent folders where the user stopped to perform an operation (newest first).
    pub recents: Vec<PathBuf>,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            window: [1000.0, 640.0],
            tabs: Vec::new(),
            active: 0,
            partner: None,
            pinned: Vec::new(),
            split_ratio: 0.5,
            web_tabs: Vec::new(),
            web_active: 0,
            recents: Vec::new(),
        }
    }
}

impl Session {
    pub fn load(path: &Path) -> Session {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str::<Session>(&s).ok())
            .map(Session::sane)
            .unwrap_or_default()
    }

    /// Clamps values from a hand-edited or damaged file into usable ranges.
    pub fn sane(mut self) -> Session {
        let ok = |v: f32| v.is_finite();
        if !(ok(self.window[0]) && ok(self.window[1])) {
            self.window = Session::default().window;
        }
        self.window = [
            self.window[0].clamp(400.0, 8000.0),
            self.window[1].clamp(300.0, 6000.0),
        ];
        if !ok(self.split_ratio) {
            self.split_ratio = 0.5;
        }
        self.split_ratio = self.split_ratio.clamp(0.15, 0.85);
        self.tabs.truncate(64);
        if self.tabs.is_empty() {
            self.active = 0;
            self.partner = None;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            self.partner = self.partner.filter(|&p| p < self.tabs.len());
        }
        if self.web_tabs.is_empty() {
            self.web_active = 0;
        } else {
            self.web_active = self.web_active.min(self.web_tabs.len() - 1);
        }
        self.pinned.retain(|&i| i < self.tabs.len());
        self.recents.truncate(50);
        self
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::write_atomic(
            path,
            &toml::to_string_pretty(self).expect("session serializes"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_repairs_bad_values() {
        let d = std::env::temp_dir().join(format!("tm-session-{}", std::process::id()));
        let p = d.join("session.toml");
        let s = Session {
            window: [1234.0, 700.0],
            tabs: vec!["/a".into(), "/b".into()],
            active: 1,
            partner: Some(0),
            pinned: vec![1],
            split_ratio: 0.3,
            web_tabs: vec!["https://duckduckgo.com".into()],
            web_active: 0,
            recents: vec!["/work".into()],
        };
        s.save(&p).unwrap();
        assert_eq!(Session::load(&p), s);
        std::fs::write(&p, "window = [1.0, 99999.0]\nsplit_ratio = 9.0\n").unwrap();
        let r = Session::load(&p);
        assert_eq!(r.window, [400.0, 6000.0]);
        assert_eq!(r.split_ratio, 0.85);
        std::fs::write(&p, "not toml {{").unwrap();
        assert_eq!(Session::load(&p), Session::default());
        assert_eq!(Session::load(&d.join("missing")), Session::default());
        let oob = Session {
            tabs: vec!["/a".into()],
            active: 9,
            partner: Some(5),
            web_tabs: vec![],
            web_active: 3,
            ..Default::default()
        }
        .sane();
        assert_eq!(oob.active, 0);
        assert_eq!(oob.partner, None);
        assert_eq!(oob.web_active, 0);
    }
}
