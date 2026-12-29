//! The bulk rename dialog: rules on the left, a live old → new preview below.

use crate::app::App;
use crate::overlays::{chip, scrim};
use crate::view::c;
use rune::tok::type_;
use rune::{Cursor, El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text, text_input};
use std::path::PathBuf;
use trailmix_core::bulk::{self, CaseMode, NumberAt, Preview, Rules, Status};
use trailmix_explorer::Command;

pub struct BulkUi {
    pub paths: Vec<PathBuf>,
    others: Vec<String>,
    pub rules: Rules,
    pub find: rune::TextEdit,
    pub replace: rune::TextEdit,
    pub prefix: rune::TextEdit,
    pub suffix: rune::TextEdit,
    pub preview: Vec<Preview>,
}

impl BulkUi {
    pub fn changes(&self) -> usize {
        self.preview
            .iter()
            .filter(|p| p.status == Status::Ok)
            .count()
    }
    pub fn problems(&self) -> usize {
        self.preview
            .iter()
            .filter(|p| matches!(p.status, Status::Problem(_)))
            .count()
    }
    pub fn can_apply(&self) -> bool {
        self.changes() > 0 && self.problems() == 0
    }

    fn refresh(&mut self) {
        let names: Vec<String> = self
            .paths
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        self.preview = bulk::preview(&names, &self.others, &self.rules);
    }
}

impl App {
    /// Opens the dialog for the selection (two or more items).
    pub fn open_bulk_rename(&mut self) {
        self.close_menu();
        let t = self.explorer.active();
        // View order, so numbering follows what the list shows.
        let paths: Vec<PathBuf> = t
            .visible()
            .filter(|e| t.selection.contains(&e.id))
            .map(|e| e.path.clone())
            .collect();
        if paths.len() < 2 {
            return self.dispatch(Command::BeginRename);
        }
        let dir = t.path().to_path_buf();
        let others = bulk::siblings_not_in(&dir, &paths);
        self.overlays.palette = None;
        self.overlays.settings = None;
        let mut ui = BulkUi {
            paths,
            others,
            rules: Rules::default(),
            find: rune::TextEdit::new(""),
            replace: rune::TextEdit::new(""),
            prefix: rune::TextEdit::new(""),
            suffix: rune::TextEdit::new(""),
            preview: Vec::new(),
        };
        ui.refresh();
        self.overlays.bulk = Some(ui);
    }

    pub fn close_bulk_rename(&mut self) {
        self.overlays.bulk = None;
    }

    /// Pulls the typed text into the rules and redraws the preview when anything changed.
    pub fn sync_bulk(&mut self) -> bool {
        let Some(ui) = self.overlays.bulk.as_mut() else {
            return false;
        };
        let typed = (
            &ui.find.text,
            &ui.replace.text,
            &ui.prefix.text,
            &ui.suffix.text,
        );
        let now = (
            &ui.rules.find,
            &ui.rules.replace,
            &ui.rules.prefix,
            &ui.rules.suffix,
        );
        if typed == now {
            return false;
        }
        ui.rules.find = ui.find.text.clone();
        ui.rules.replace = ui.replace.text.clone();
        ui.rules.prefix = ui.prefix.text.clone();
        ui.rules.suffix = ui.suffix.text.clone();
        ui.refresh();
        true
    }

    /// Changes a rule that is not text (a chip or stepper) and refreshes the preview.
    pub fn bulk_set(&mut self, f: impl FnOnce(&mut Rules)) {
        if let Some(ui) = self.overlays.bulk.as_mut() {
            f(&mut ui.rules);
            ui.refresh();
        }
    }

    pub fn bulk_apply(&mut self) {
        let Some(ui) = self.overlays.bulk.as_ref() else {
            return;
        };
        if !ui.can_apply() {
            return;
        }
        let renames: Vec<(PathBuf, String)> = ui
            .paths
            .iter()
            .zip(&ui.preview)
            .filter(|(_, p)| p.status == Status::Ok)
            .map(|(path, p)| (path.clone(), p.new.clone()))
            .collect();
        self.overlays.bulk = None;
        self.notice = None;
        self.info = None;
        self.run(trailmix_explorer::Effect::BulkRename(renames));
    }
}

// ---- view

const W: f32 = 720.0;

pub fn dialog(s: &App, window: (f32, f32)) -> El {
    let Some(ui) = &s.overlays.bulk else {
        return el();
    };
    let k = &s.theme.tokens;
    let w = (window.0 - 32.0).clamp(360.0, W);
    let h = (window.1 - 40.0).clamp(300.0, 640.0);
    let (x, y) = crate::ui::dialog_origin(
        s,
        "bulk",
        ((window.0 - w) / 2.0, (window.1 - h) / 2.0),
        (w, h),
        window,
    );
    let label = |t: &str| text(t.to_string()).color(c(&k.text_secondary)).w(84.0);
    let field = |key: &'static str,
                 name: &str,
                 ph: &str,
                 edit: fn(&mut App) -> &mut rune::TextEdit,
                 value: &rune::TextEdit| {
        let _ = ph;
        row().gap(8.0).items_center().child(label(name)).child(
            el().grow(1.0)
                .h(30.0)
                .px(8.0)
                .radius(6.0)
                .items_center()
                .fill(c(&k.bg_recessed))
                .child(
                    crate::view::ink(text_input(value, type_::BODY), k)
                        .key(key)
                        .label(name.to_string())
                        .single_line()
                        .w_full()
                        .on_edit(move |s: &mut App| edit(s))
                        .on_input_key(|s: &mut App, ev: &KeyEvent, _: &mut Tx| match ev.key {
                            Key::Escape => {
                                s.close_bulk_rename();
                                true
                            }
                            _ => false,
                        })
                        .on_submit(|s: &mut App, _| s.bulk_apply()),
                ),
        )
    };
    fn ed(s: &mut App, f: fn(&mut BulkUi) -> &mut rune::TextEdit) -> &mut rune::TextEdit {
        f(s.overlays.bulk.as_mut().expect("bulk rename open"))
    }
    let r = &ui.rules;
    let case_chips = [
        ("Keep", CaseMode::Keep),
        ("lower", CaseMode::Lower),
        ("UPPER", CaseMode::Upper),
        ("Title", CaseMode::Title),
    ]
    .into_iter()
    .fold(row().gap(6.0).items_center(), |row_, (name, mode)| {
        row_.child(chip(
            k,
            format!("bulk-case-{name}"),
            name,
            r.case == mode,
            move |s| s.bulk_set(|r| r.case = mode),
        ))
    });
    let number_chips = [
        ("Off", NumberAt::Off),
        ("After name", NumberAt::End),
        ("Before name", NumberAt::Start),
    ]
    .into_iter()
    .fold(row().gap(6.0).items_center(), |row_, (name, at)| {
        row_.child(chip(
            k,
            format!("bulk-num-{name}"),
            name,
            r.number == at,
            move |s| s.bulk_set(|r| r.number = at),
        ))
    });
    let stepper =
        |key: &'static str, name: &str, v: u32, lo: u32, hi: u32, set: fn(&mut Rules, u32)| {
            row()
                .gap(6.0)
                .items_center()
                .child(text(name.to_string()).color(c(&k.text_secondary)))
                .child(chip(k, format!("{key}-dec"), "−", false, move |s| {
                    s.bulk_set(|r| set(r, v.saturating_sub(1).max(lo)))
                }))
                .child(text(v.to_string()).color(c(&k.text_primary)).w(28.0))
                .child(chip(k, format!("{key}-inc"), "+", false, move |s| {
                    s.bulk_set(|r| set(r, (v + 1).min(hi)))
                }))
        };
    let numbering = if r.number == NumberAt::Off {
        number_chips
    } else {
        number_chips
            .child(stepper("bulk-start", "start", r.start, 0, 99999, |r, v| {
                r.start = v
            }))
            .child(stepper("bulk-digits", "digits", r.digits, 1, 8, |r, v| {
                r.digits = v
            }))
    };

    let row_count = ui.preview.len();
    let row_h = if ui.problems() > 0 { 42.0 } else { 28.0 };
    let rows = col()
        .key("bulk-rows")
        .w_full()
        .padding(6.0)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            row_count,
            row_h,
            move |_s: &App, i| std::borrow::Cow::Owned(format!("bulk-row-{i}")),
            move |s: &App, i| {
                let Some(p) = s.overlays.bulk.as_ref().and_then(|u| u.preview.get(i)) else {
                    return el().h(row_h);
                };
                let k = &s.theme.tokens;
                let (new_color, note) = match &p.status {
                    Status::Ok => (c(&k.accent), String::new()),
                    Status::Unchanged => (c(&k.text_secondary), String::new()),
                    Status::Problem(why) => (c(&k.danger_text), why.clone()),
                };
                row()
                    .key(format!("bulk-row-{i}"))
                    .w_full()
                    .h(row_h)
                    .px(8.0)
                    .gap(10.0)
                    .items_center()
                    .child(
                        text(p.old.clone())
                            .color(c(&k.text_primary))
                            .truncate()
                            .grow(1.0),
                    )
                    .child(text("→").color(c(&k.text_secondary)))
                    .child({
                        let mut cell = col()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(text(p.new.clone()).color(new_color).truncate());
                        if !note.is_empty() {
                            cell = cell.child(text(note).color(c(&k.danger_text)).truncate());
                        }
                        cell
                    })
            },
        )
        .virtual_rows_version(row_count.wrapping_mul(31).wrapping_add(ui.changes()));
    let n = ui.changes();
    let summary = if ui.problems() > 0 {
        format!("{} problem(s): fix them to continue", ui.problems())
    } else if n == 0 {
        "Nothing to rename yet".to_string()
    } else {
        format!("{n} of {} will be renamed", ui.preview.len())
    };
    let apply = ui.can_apply();
    let panel = col()
        .key("bulk")
        .role("dialog")
        .label("Rename items")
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
        .child(
            col()
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .child(crate::ui::drag_handle(
                    row().w_full().h(22.0).items_center().child(
                        text(format!("Rename {} items", ui.paths.len())).color(c(&k.text_primary)),
                    ),
                    "bulk",
                ))
                .child(field(
                    "bulk-find",
                    "Find",
                    "",
                    |s| ed(s, |u| &mut u.find),
                    &ui.find,
                ))
                .child(field(
                    "bulk-replace",
                    "Replace with",
                    "",
                    |s| ed(s, |u| &mut u.replace),
                    &ui.replace,
                ))
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(label("Options"))
                        .child(chip(
                            k,
                            "bulk-matchcase".into(),
                            "Match case",
                            r.match_case,
                            |s| s.bulk_set(|r| r.match_case = !r.match_case),
                        ))
                        .child(chip(
                            k,
                            "bulk-ext".into(),
                            "Include extension",
                            r.include_extension,
                            |s| s.bulk_set(|r| r.include_extension = !r.include_extension),
                        )),
                )
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(label("Case"))
                        .child(case_chips),
                )
                .child(field(
                    "bulk-prefix",
                    "Add before",
                    "",
                    |s| ed(s, |u| &mut u.prefix),
                    &ui.prefix,
                ))
                .child(field(
                    "bulk-suffix",
                    "Add after",
                    "",
                    |s| ed(s, |u| &mut u.suffix),
                    &ui.suffix,
                ))
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(label("Numbering"))
                        .child(numbering),
                ),
        )
        .child(el().w_full().h(1.0).fill(c(&k.border_subtle)))
        .child(
            col()
                .key("bulk-preview")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rows),
        )
        .child(el().w_full().h(1.0).fill(c(&k.border_subtle)))
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(8.0)
                .items_center()
                .child(
                    text(summary)
                        .color(if ui.problems() > 0 {
                            c(&k.danger_text)
                        } else {
                            c(&k.text_secondary)
                        })
                        .grow(1.0),
                )
                .child(chip(k, "bulk-cancel".into(), "Cancel", false, |s| {
                    s.close_bulk_rename()
                }))
                .child(if apply {
                    chip(k, "bulk-apply".into(), "Rename", true, |s| s.bulk_apply())
                } else {
                    el().key("bulk-apply")
                        .role("button")
                        .label("Rename")
                        .h(28.0)
                        .px(12.0)
                        .radius(6.0)
                        .center()
                        .fill(c(&k.bg_recessed))
                        .hit()
                        .cursor(Cursor::NotAllowed)
                        .child(text("Rename").color(c(&k.text_secondary)))
                }),
        );
    let panel = crate::glass::float(s, panel, 14.0, w);
    scrim(s, "bulk-layer", window)
        .modal(true, |s: &mut App| s.close_bulk_rename())
        .child(panel)
}
