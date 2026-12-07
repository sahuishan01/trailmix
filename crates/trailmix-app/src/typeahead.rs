//! Type-ahead: typing a name in the file list jumps to the first entry that starts with it.

use crate::app::App;
use std::time::{Duration, Instant};
use trailmix_explorer::{Command, Select};

const WINDOW: Duration = Duration::from_millis(1000);

impl App {
    /// Nothing else is taking typed text right now.
    pub fn address_focus_free(&self) -> bool {
        !self.editing_address && self.explorer.active().renaming.is_none()
    }

    /// Adds `typed` to the jump text (which restarts after a pause) and selects the match.
    /// Returns whether the key was used.
    pub fn type_ahead(&mut self, typed: &str) -> bool {
        let printable = !typed.is_empty() && typed.chars().all(|c| !c.is_control());
        if !printable || (typed.trim().is_empty() && self.type_buf.0.is_empty()) {
            return false;
        }
        let now = Instant::now();
        if self
            .type_buf
            .1
            .is_none_or(|t| now.duration_since(t) > WINDOW)
        {
            self.type_buf.0.clear();
        }
        self.type_buf.0.push_str(typed);
        self.type_buf.1 = Some(now);
        let want = self.type_buf.0.to_lowercase();
        let hit = self
            .explorer
            .active()
            .visible()
            .find(|e| e.name.to_lowercase().starts_with(&want))
            .map(|e| e.id);
        if let Some(id) = hit {
            self.dispatch(Command::Select(Select::Only(id)));
        }
        true
    }
}
