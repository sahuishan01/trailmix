//! "What's new": the release notes shipped inside the app (`release-notes.md`). They open once
//! after an update, showing every section newer than the build last seen, and again on request.

use crate::app::App;
use crate::overlays::{scrim, small_chip};
use crate::view::c;
use rune::tok::type_;
use rune::{ScrollSpec, col, el, row, spacer, text};

const NOTES: &str = include_str!("../release-notes.md");
/// Most sections shown at once.
const MAX_SECTIONS: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub build: u32,
    pub title: String,
    pub bullets: Vec<String>,
}

/// Reads `## Build N — Title` sections with `- ` bullets, newest first as written.
pub fn parse(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## Build ") {
            let (num, title) = h.split_once('—').unwrap_or((h, ""));
            out.push(Section {
                build: num.trim().parse().unwrap_or(0),
                title: title.trim().to_string(),
                bullets: Vec::new(),
            });
        } else if let Some(b) = line.strip_prefix("- ")
            && let Some(s) = out.last_mut()
        {
            s.bullets.push(b.trim().to_string());
        }
    }
    out
}

/// The sections to show: everything newer than `seen` and not newer than `current`; when there
/// is none (opened on request), the latest few.
pub fn select(all: &[Section], seen: u32, current: u32) -> Vec<Section> {
    let cap = if current == 0 { u32::MAX } else { current };
    let mut fresh: Vec<Section> = all
        .iter()
        .filter(|s| s.build > seen && s.build <= cap)
        .cloned()
        .collect();
    if fresh.is_empty() {
        fresh = all.iter().take(3).cloned().collect();
    }
    fresh.truncate(MAX_SECTIONS);
    fresh
}

pub struct WhatsNew {
    pub sections: Vec<Section>,
}

impl App {
    /// Called once at start: shows the notes when this build is newer than the one last seen.
    pub fn maybe_show_whats_new(&mut self) {
        // Sections are numbered by their own counter, not the CI run number (the two drift
        // apart), so a new section shows once whatever build number the release got.
        let all = parse(NOTES);
        let latest = all.iter().map(|s| s.build).max().unwrap_or(0);
        if trailmix_update::Version::current().3 == 0 || self.settings.last_seen_notes >= latest {
            return;
        }
        let sections = select(&all, self.settings.last_seen_notes, u32::MAX);
        self.whats_new = Some(WhatsNew { sections });
    }

    pub fn open_whats_new(&mut self) {
        let sections = select(&parse(NOTES), u32::MAX, u32::MAX);
        self.whats_new = Some(WhatsNew { sections });
    }

    pub fn close_whats_new(&mut self) {
        self.whats_new = None;
        let latest = parse(NOTES).iter().map(|s| s.build).max().unwrap_or(0);
        if latest > self.settings.last_seen_notes {
            self.settings.last_seen_notes = latest;
            self.save_settings();
        }
    }
}

pub fn dialog(s: &App, window: (f32, f32)) -> rune::El {
    let Some(n) = &s.whats_new else { return el() };
    let k = &s.theme.tokens;
    let w = (window.0 - 32.0).clamp(320.0, 560.0);
    let h = (window.1 - 60.0).clamp(280.0, 520.0);
    let (x, y) = crate::ui::dialog_origin(
        s,
        "news",
        ((window.0 - w) / 2.0, (window.1 - h) / 2.0),
        (w, h),
        window,
    );
    let mut body = col()
        .key("news-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(20.0)
        .py(14.0)
        .gap(14.0);
    for sec in &n.sections {
        let mut block = col().w_full().gap(6.0).child(
            text(format!("Build {} · {}", sec.build, sec.title))
                .font(type_::TITLE)
                .color(c(&k.text_primary))
                .wrap_anywhere(),
        );
        for b in &sec.bullets {
            block = block.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(text("•").color(c(&k.accent)))
                    .child(
                        text(b.replace("**", ""))
                            .color(c(&k.text_secondary))
                            .wrap()
                            .shrink()
                            .min_w(0.0)
                            .grow(1.0),
                    ),
            );
        }
        body = body.child(block);
    }
    let panel = col()
        .key("news")
        .role("dialog")
        .label("What's new")
        .absolute(x, y)
        .w(w)
        .h(h)
        .radius(14.0)
        .fill(crate::glass::fill(
            s,
            &k.bg_elevated,
            crate::glass::Surface::Elevated,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .child(crate::ui::drag_handle(
            row()
                .w_full()
                .h(48.0)
                .px(20.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], c(&k.border_subtle))
                .child(
                    text("What's new in Trailmix")
                        .font(type_::TITLE)
                        .color(c(&k.text_primary)),
                )
                .child(spacer())
                .child(small_chip(k, "news-close".into(), "Got it", true, |s| {
                    s.close_whats_new()
                })),
            "news",
        ))
        .child(body);
    let panel = crate::glass::float(s, panel, 14.0, w);
    scrim(s, "news-layer", window)
        .modal(true, |s: &mut App| s.close_whats_new())
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_notes_parse_newest_first_with_bullets() {
        let all = parse(NOTES);
        assert!(all.len() >= 4);
        assert!(
            all.windows(2).all(|w| w[0].build > w[1].build),
            "newest first"
        );
        assert!(
            all.iter()
                .all(|s| s.build > 0 && !s.title.is_empty() && !s.bullets.is_empty())
        );
    }

    #[test]
    fn only_sections_since_the_last_seen_build_are_shown() {
        let all = parse("## Build 9 — C\n- c\n## Build 7 — B\n- b\n## Build 3 — A\n- a\n");
        let got = select(&all, 5, 9);
        assert_eq!(got.iter().map(|s| s.build).collect::<Vec<_>>(), vec![9, 7]);
        // Nothing new: opened on request, the latest few are shown.
        assert_eq!(select(&all, 9, 9).len(), 3);
        // Notes written for a later build than the one running are not shown early.
        assert_eq!(
            select(&all, 0, 7)
                .iter()
                .map(|s| s.build)
                .collect::<Vec<_>>(),
            vec![7, 3]
        );
    }
}
