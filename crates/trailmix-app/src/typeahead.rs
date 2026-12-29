//! Type-ahead: typing a name in the file list jumps to the first entry that starts with it.

use crate::app::App;
use std::time::{Duration, Instant};
use trailmix_explorer::{Command, Row, Select};

const WINDOW: Duration = Duration::from_millis(1000);

/// Returns the new Y scroll offset needed to keep `[top, top + item_h]` visible,
/// or `None` if it is already fully in view (or viewport metrics are unknown).
pub(crate) fn scroll_offset_for(
    top: f32,
    item_h: f32,
    offset: f32,
    max: f32,
    view_h: f32,
) -> Option<f32> {
    if view_h <= 0.0 || max <= 0.0 {
        return None;
    }
    let bot = top + item_h;
    let target = if top < offset {
        top
    } else if bot > offset + view_h {
        bot - view_h
    } else {
        return None;
    };
    Some(target.clamp(0.0, max))
}

impl App {
    /// Nothing else is taking typed text right now.
    pub fn address_focus_free(&self) -> bool {
        !self.editing_address && self.explorer.active().renaming.is_none()
    }

    /// True when the user is mid-jump inside the type-ahead window; clears expired jump text.
    pub fn type_ahead_active(&mut self) -> bool {
        if self.type_buf.0.is_empty() {
            return false;
        }
        let expired = self
            .type_buf
            .1
            .is_none_or(|t| Instant::now().duration_since(t) > WINDOW);
        if expired {
            self.type_buf.0.clear();
            false
        } else {
            true
        }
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
            self.pending_scroll = Some(id);
        }
        true
    }

    /// Computes `(scroll_key, target_y)` to reveal the pending type-ahead match, if off-screen.
    pub(crate) fn take_pending_scroll(&mut self) -> Option<(String, f32)> {
        let id = self.pending_scroll.take()?;
        let right = self.explorer.partner().is_some()
            && self.explorer.partner_index() < Some(self.explorer.active_index());
        let side = usize::from(right);
        let list_key = if right {
            "p-list-scroll".to_string()
        } else {
            "list-scroll".to_string()
        };
        let tab = self.explorer.active();
        let (top, item_h) = if self.grid_for(tab.path()) {
            let cols = crate::grid::columns(self, false).max(1);
            let mut entry_idx = 0usize;
            let mut found = None;
            for i in 0..tab.display_len() {
                if let Some(Row::Entry(e)) = tab.display_row(i) {
                    if e.id == id {
                        found = Some(entry_idx);
                        break;
                    }
                    entry_idx += 1;
                }
            }
            let r = found? / cols;
            (r as f32 * crate::grid::TILE_H, crate::grid::TILE_H)
        } else {
            let d = (0..tab.display_len())
                .find(|&i| matches!(tab.display_row(i), Some(Row::Entry(e)) if e.id == id))?;
            (d as f32 * crate::view::ROW_H, crate::view::ROW_H)
        };
        let [offset, max, view_h] = self.scroll_pos[side].get();
        scroll_offset_for(top, item_h, offset, max, view_h).map(|y| (list_key, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_offset_brings_out_of_view_items_inside_viewport() {
        // Above viewport -> snap top to offset.
        assert_eq!(
            scroll_offset_for(64.0, 32.0, 160.0, 500.0, 200.0),
            Some(64.0)
        );
        // Below viewport -> snap bottom to offset + view_h.
        assert_eq!(
            scroll_offset_for(400.0, 32.0, 100.0, 500.0, 200.0),
            Some(232.0)
        );
        // Already fully visible -> no scroll.
        assert_eq!(scroll_offset_for(128.0, 32.0, 100.0, 500.0, 200.0), None);
        // Clamped to max.
        assert_eq!(
            scroll_offset_for(700.0, 32.0, 100.0, 500.0, 200.0),
            Some(500.0)
        );
        // Unknown viewport or non-scrollable list -> no scroll.
        assert_eq!(scroll_offset_for(400.0, 32.0, 0.0, 500.0, 0.0), None);
        assert_eq!(scroll_offset_for(400.0, 32.0, 0.0, 0.0, 200.0), None);
    }
}
