//! The duplicate finder: scans the open folder (and everything inside it) on a worker, lists
//! the groups of identical files, and moves the ones the user ticks to the Trash (so Undo works).
//! At least one copy in every group is always kept.

use crate::app::{App, Msg};
use crate::overlays::{scrim, small_chip};
use crate::view::c;
use rune::tok::type_;
use rune::{GrowthSpec, ScrollSpec, col, el, row, spacer, text};
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use trailmix_core::dupes::{Group, Phase, Progress};
use trailmix_core::fmt::human_size;

pub struct Dupes {
    pub(crate) token: u64,
    pub root: PathBuf,
    pub(crate) cancel: Arc<AtomicBool>,
    pub progress: Progress,
    /// `None` while scanning.
    pub groups: Option<Vec<Group>>,
    /// Files that will go to the Trash.
    pub marked: HashSet<PathBuf>,
}

impl Dupes {
    pub fn marked_bytes(&self) -> u64 {
        self.groups.iter().flatten().fold(0, |sum, g| {
            sum + g.size * g.files.iter().filter(|f| self.marked.contains(*f)).count() as u64
        })
    }
}

impl App {
    pub fn open_dupes(&mut self) {
        self.close_dupes();
        self.dupes_token += 1;
        let token = self.dupes_token;
        let root = self.explorer.active().path().to_path_buf();
        let cancel = Arc::new(AtomicBool::new(false));
        self.dupes = Some(Dupes {
            token,
            root: root.clone(),
            cancel: cancel.clone(),
            progress: Progress::default(),
            groups: None,
            marked: HashSet::new(),
        });
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-duplicates", move || {
            let wake = || {
                if let Some(w) = &waker {
                    w();
                }
            };
            let found = trailmix_core::dupes::find(&root, &cancel, &mut |p| {
                let _ = tx.send(Msg::DupesProgress { token, p });
                wake();
            });
            let _ = tx.send(Msg::DupesDone { token, found });
            wake();
        });
        if spawned.is_err() {
            self.dupes = None;
            self.notice = Some("Could not start the duplicate scan".into());
        }
    }

    pub fn close_dupes(&mut self) {
        if let Some(d) = self.dupes.take() {
            d.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn on_dupes_progress(&mut self, token: u64, p: Progress) {
        if let Some(d) = self.dupes.as_mut().filter(|d| d.token == token) {
            d.progress = p;
        }
    }

    pub fn on_dupes_done(&mut self, token: u64, found: Option<Vec<Group>>) {
        let Some(d) = self.dupes.as_mut().filter(|d| d.token == token) else {
            return;
        };
        let Some(groups) = found else {
            self.dupes = None;
            return;
        };
        // Pre-tick every copy but the first, so the common case is one click.
        d.marked = groups
            .iter()
            .flat_map(|g| g.files.iter().skip(1).cloned())
            .collect();
        d.groups = Some(groups);
    }

    /// Ticks or unticks a copy. The last unticked copy of a group cannot be ticked.
    pub fn toggle_dupe(&mut self, path: &PathBuf) {
        let Some(d) = self.dupes.as_mut() else { return };
        if d.marked.remove(path) {
            return;
        }
        let Some(g) = d
            .groups
            .iter()
            .flatten()
            .find(|g| g.files.iter().any(|f| f == path))
        else {
            return;
        };
        let kept = g.files.iter().filter(|f| !d.marked.contains(*f)).count();
        if kept > 1 {
            d.marked.insert(path.clone());
        } else {
            self.notice = Some("Keep at least one copy of each file".into());
        }
    }

    pub fn trash_dupes(&mut self) {
        let Some(d) = self.dupes.take() else { return };
        let mut paths: Vec<PathBuf> = d.marked.into_iter().collect();
        paths.sort();
        if !paths.is_empty() {
            self.trash_paths(paths);
        }
    }
}

enum Line<'a> {
    Head(&'a Group),
    File(&'a PathBuf),
}

const LINE_H: f32 = 30.0;

pub fn dialog(s: &App, window: (f32, f32)) -> rune::El {
    let Some(d) = &s.dupes else { return el() };
    let k = &s.theme.tokens;
    let w = (window.0 - 32.0).clamp(360.0, 720.0);
    let h = (window.1 - 60.0).clamp(300.0, 600.0);
    let (x, y) = crate::ui::dialog_origin(
        s,
        "dupes",
        ((window.0 - w) / 2.0, (window.1 - h) / 2.0),
        (w, h),
        window,
    );
    let status = match &d.groups {
        None => match d.progress.phase {
            Phase::Listing => format!(
                "Looking through {} files in {}…",
                d.progress.files_seen,
                d.root.display()
            ),
            Phase::Hashing => format!("Comparing {} candidates…", d.progress.candidates),
        },
        Some(g) if g.is_empty() => "No duplicate files here".to_string(),
        Some(g) => {
            let wasted: u64 = g.iter().map(Group::wasted).sum();
            format!(
                "{} groups of identical files · {} could be freed",
                g.len(),
                human_size(wasted)
            )
        }
    };
    let n = d.marked.len();
    let body = match &d.groups {
        Some(groups) if !groups.is_empty() => {
            let lines: Vec<(bool, usize, usize)> = groups
                .iter()
                .enumerate()
                .flat_map(|(gi, g)| {
                    std::iter::once((true, gi, 0))
                        .chain((0..g.files.len()).map(move |fi| (false, gi, fi)))
                })
                .collect();
            let count = lines.len();
            col()
                .key("dupes-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .key("dupes-rows")
                        .w_full()
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            count,
                            LINE_H,
                            move |_: &App, i| Cow::Owned(format!("dupe-line-{i}")),
                            move |s: &App, i| {
                                let (head, gi, fi) = lines[i];
                                let groups = s.dupes.as_ref().and_then(|d| d.groups.as_ref());
                                let Some(g) = groups.and_then(|g| g.get(gi)) else {
                                    return el().h(LINE_H);
                                };
                                let line = if head {
                                    Line::Head(g)
                                } else {
                                    Line::File(&g.files[fi])
                                };
                                line_view(s, line, gi, fi)
                            },
                        ),
                )
        }
        _ => col()
            .w_full()
            .grow(1.0)
            .padding(20.0)
            .child(text(status.clone()).color(c(&k.text_secondary))),
    };
    let panel = col()
        .key("dupes")
        .role("dialog")
        .label("Find duplicate files")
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
                    text("Duplicate files")
                        .font(type_::TITLE)
                        .color(c(&k.text_primary)),
                )
                .child(spacer())
                .child(small_chip(k, "dupes-close".into(), "Close", false, |s| {
                    s.close_dupes()
                })),
            "dupes",
        ))
        .child(
            text(status)
                .color(c(&k.text_secondary))
                .truncate()
                .px(20.0)
                .py(8.0),
        )
        .child(body)
        .child(
            row()
                .w_full()
                .h(52.0)
                .px(20.0)
                .gap(10.0)
                .items_center()
                .border_sides([1.0, 0.0, 0.0, 0.0], c(&k.border_subtle))
                .child(
                    text(format!("{n} selected · {}", human_size(d.marked_bytes())))
                        .color(c(&k.text_secondary)),
                )
                .child(spacer())
                .child(small_chip(
                    k,
                    "dupes-trash".into(),
                    "Move selected to Trash",
                    n > 0,
                    |s| s.trash_dupes(),
                )),
        );
    let panel = crate::glass::float(s, panel, 14.0, w);
    scrim(s, "dupes-layer", window)
        .modal(true, |s: &mut App| s.close_dupes())
        .child(panel)
}

fn line_view(s: &App, line: Line, gi: usize, fi: usize) -> rune::El {
    let k = &s.theme.tokens;
    match line {
        Line::Head(g) => {
            let name = g.files[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            row()
                .w_full()
                .h(LINE_H)
                .px(20.0)
                .items_center()
                .gap(8.0)
                .child(text(name).color(c(&k.text_primary)).truncate().grow(1.0))
                .child(
                    text(format!(
                        "{} copies · {} each",
                        g.files.len(),
                        human_size(g.size)
                    ))
                    .font(type_::LABEL)
                    .color(c(&k.text_secondary)),
                )
        }
        Line::File(path) => {
            let marked = s.dupes.as_ref().is_some_and(|d| d.marked.contains(path));
            let p = path.clone();
            row()
                .key(format!("dupe-{gi}-{fi}"))
                .role("checkbox")
                .label(path.display().to_string())
                .w_full()
                .h(LINE_H)
                .px(28.0)
                .gap(10.0)
                .items_center()
                .hover_fill(c(&k.row_hover))
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut App| s.toggle_dupe(&p))
                .child(
                    el().size(14.0, 14.0)
                        .radius(4.0)
                        .border(1.0, c(&k.border_strong))
                        .fill(if marked {
                            c(&k.accent)
                        } else {
                            rune::color::Color::TRANSPARENT
                        }),
                )
                .child(
                    text(path.display().to_string())
                        .color(c(&k.text_primary))
                        .truncate_middle()
                        .grow(1.0),
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_dupe_refuses_to_mark_last_remaining_copy() {
        let a = PathBuf::from("/d/a");
        let b = PathBuf::from("/d/b");
        let mut app = App::new(std::env::temp_dir(), trailmix_settings::Settings::default());
        app.dupes = Some(Dupes {
            token: 1,
            root: PathBuf::from("/d"),
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Progress::default(),
            groups: Some(vec![Group {
                size: 10,
                files: vec![a.clone(), b.clone()],
            }]),
            marked: HashSet::new(),
        });
        app.toggle_dupe(&a);
        assert!(app.dupes.as_ref().unwrap().marked.contains(&a));
        app.toggle_dupe(&b);
        assert!(!app.dupes.as_ref().unwrap().marked.contains(&b));
        assert!(app.notice.is_some());
    }
}
