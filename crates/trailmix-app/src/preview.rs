//! The preview pane: shows the selected file (image, text, folder contents or a note), read-only.
//! Reading happens on a background task with hard size limits (`trailmix_core::preview`).

use crate::app::{App, Msg};
use crate::view::c;
use rune::tok::type_;
use rune::{Cursor, Cx, El, Phase, SurfaceFit, Tx, col, el, row, text};
use std::path::PathBuf;
use trailmix_core::fmt::human_size;
use trailmix_core::preview::Preview;

pub const MIN_W: f32 = 200.0;
pub const MAX_W: f32 = 800.0;

type PreviewStamp = Option<(Option<std::time::SystemTime>, u64)>;

pub struct PreviewState {
    pub(crate) token: u64,
    pub path: PathBuf,
    /// `(modified, size)` of the previewed entry when started, so disk edits trigger a refresh.
    pub(crate) stamp: PreviewStamp,
    /// `None` while it is being read.
    pub content: Option<Preview>,
}

impl App {
    /// The path and metadata stamp the pane should show: the single selected item of the focused pane.
    fn preview_subject(&self) -> Option<(PathBuf, PreviewStamp)> {
        if !self.settings.show_preview && !self.quick_look {
            return None;
        }
        let tab = self.explorer.active();
        let path = match tab.selected_paths().as_slice() {
            [one] => one.clone(),
            _ => return None,
        };
        let stamp = tab
            .visible()
            .find(|e| e.path == path)
            .map(|e| (e.modified, e.size));
        Some((path, stamp))
    }

    /// Starts reading when the subject or its metadata changed. Returns true if the view needs a redraw.
    pub fn sync_preview(&mut self) -> bool {
        let want = self.preview_subject();
        if want.as_ref().map(|(p, st)| (p, st))
            == self.preview.as_ref().map(|p| (&p.path, &p.stamp))
        {
            return false;
        }
        let Some((path, stamp)) = want else {
            self.preview = None;
            return true;
        };
        self.preview_zoom = 1.0;
        if self.preview.as_ref().map(|p| &p.path) != Some(&path) && !self.keep_pdf_page {
            self.pdf_page = 0;
        }
        self.keep_pdf_page = false;
        let (pdf_page, pdf_cache) = (self.pdf_page, self.pdf_cache_dir());
        self.preview_token += 1;
        let token = self.preview_token;
        self.preview = Some(PreviewState {
            token,
            path: path.clone(),
            stamp,
            content: None,
        });
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-preview", move || {
            let content = if crate::pdf::is_pdf(&path) {
                crate::pdf::preview(&path, pdf_page, &pdf_cache)
            } else {
                trailmix_core::preview::preview(&path)
            };
            let _ = tx.send(Msg::Preview { token, content });
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.preview = None;
        }
        true
    }

    fn pdf_cache_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .map(|p| p.join("cache").join("pdf"))
            .unwrap_or_else(|| std::env::temp_dir().join("trailmix-pdf"))
    }

    /// Shows another page of the PDF in the pane.
    pub fn set_pdf_page(&mut self, page: usize) {
        self.pdf_page = page;
        self.keep_pdf_page = true;
        self.preview = None;
    }

    /// Width the preview pane (and its divider) takes from the window, 0 when off.
    pub fn preview_extent(&self) -> f32 {
        if self.settings.show_preview {
            self.settings.preview_width.clamp(MIN_W, MAX_W) + 6.0
        } else {
            0.0
        }
    }

    pub fn set_preview(&mut self, on: bool) {
        self.settings.show_preview = on;
        if !on {
            self.preview = None;
        }
        self.save_settings();
    }

    pub fn set_preview_width(&mut self, w: f32) {
        self.settings.preview_width = w.clamp(MIN_W, MAX_W);
    }
}

/// The divider between the list and the pane: drag it sideways to resize.
fn divider(s: &App) -> El {
    let k = &s.theme.tokens;
    el().key("preview-divider")
        .role("separator")
        .label("Resize preview pane")
        .w(6.0)
        .h_full()
        .cursor(Cursor::ResizeColumn)
        .center()
        .on_drag(
            |s: &mut App, d: &mut rune::Drag, _: &mut Tx| match d.phase {
                Phase::Down => d.data = s.settings.preview_width,
                Phase::Move => s.set_preview_width(d.data - d.dx),
                Phase::Up => {
                    s.set_preview_width(d.data - d.dx);
                    s.save_settings();
                }
            },
        )
        .child(el().w(1.0).h_full().fill(c(&k.border_subtle)))
}

/// What the preview shows for the selected item, `w` points wide.
pub(crate) fn body(s: &App, cx: &Cx<App>, w: f32, quick: bool) -> El {
    let k = &s.theme.tokens;
    // The pane and Quick Look can both be on screen, so their keys must differ.
    let kp = |key: &str| {
        if quick {
            format!("ql-{key}")
        } else {
            key.to_string()
        }
    };
    let muted = |t: String| text(t).font(type_::LABEL).color(c(&k.text_muted)).wrap();
    let mut body = col()
        .key(kp("preview-body"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(16.0)
        .py(16.0)
        .gap(10.0);
    match &s.preview {
        None => body = body.child(muted("Select a file to preview it.".into())),
        Some(p) => {
            let name = p
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.path.display().to_string());
            body = body.child(
                text(name)
                    .font(type_::TITLE)
                    .color(c(&k.text_primary))
                    .wrap_anywhere(),
            );
            body = body.child(crate::ui::hrule(c(&k.border_subtle)));
            match &p.content {
                None => body = body.child(muted("Loading…".into())),
                Some(Preview::Image { path, size }) => {
                    let zoom = s.preview_zoom;
                    body = body.child(
                        row()
                            .gap(6.0)
                            .items_center()
                            .child(muted(human_size(*size)))
                            .child(rune::spacer())
                            .child(crate::overlays::small_chip(
                                k,
                                kp("zoom-out"),
                                "−",
                                false,
                                |s| s.preview_zoom = (s.preview_zoom / 1.5).max(1.0),
                            ))
                            .child(crate::overlays::small_chip(
                                k,
                                kp("zoom-fit"),
                                if zoom > 1.0 { "Fit" } else { "Fit ✓" },
                                zoom <= 1.0,
                                |s| s.preview_zoom = 1.0,
                            ))
                            .child(crate::overlays::small_chip(
                                k,
                                kp("zoom-in"),
                                "+",
                                false,
                                |s| s.preview_zoom = (s.preview_zoom * 1.5).min(8.0),
                            )),
                    );
                    if let Some(cache) = &s.images {
                        let scale = cx.env().scale.max(1.0);
                        let img = cache.file_scaled(path, w * zoom, scale);
                        let shown = el()
                            .key(kp("preview-image"))
                            .role("image")
                            .label("Image preview")
                            .pixels_fit(img.pixels(), SurfaceFit::Fit);
                        body = body.child(if zoom > 1.0 {
                            // Zoomed in: the picture is bigger than the pane and scrolls.
                            col()
                                .key(kp("preview-zoomed"))
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .scroll_xy()
                                .child(shown.size(w * zoom, w * zoom))
                        } else {
                            shown.w_full().grow(1.0).min_h(0.0)
                        });
                    }
                }
                Some(Preview::Pdf {
                    png,
                    page,
                    pages,
                    size,
                }) => {
                    let (page, pages) = (*page, *pages);
                    body = body.child(
                        row()
                            .gap(6.0)
                            .items_center()
                            .child(muted(format!(
                                "{} · page {} of {pages}",
                                human_size(*size),
                                page + 1
                            )))
                            .child(rune::spacer())
                            .child(crate::overlays::small_chip(
                                k,
                                kp("pdf-prev"),
                                "‹",
                                false,
                                move |s| s.set_pdf_page(page.saturating_sub(1)),
                            ))
                            .child(crate::overlays::small_chip(
                                k,
                                kp("pdf-next"),
                                "›",
                                false,
                                move |s| s.set_pdf_page((page + 1).min(pages - 1)),
                            )),
                    );
                    if let Some(cache) = &s.images {
                        let scale = cx.env().scale.max(1.0);
                        let img = cache.file_scaled(png, w, scale);
                        body = body.child(
                            col()
                                .key(kp("preview-pdf"))
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .scroll(rune::ScrollSpec {
                                    stick_bottom: false,
                                })
                                .child(
                                    el().role("image")
                                        .label("PDF page")
                                        .pixels_fit(img.pixels(), SurfaceFit::Fit)
                                        .w_full()
                                        .h(w * 1.4),
                                ),
                        );
                    }
                }
                Some(Preview::Text {
                    text: t,
                    truncated,
                    size,
                }) => {
                    body = body.child(muted(if *truncated {
                        format!("{} · showing the start", human_size(*size))
                    } else {
                        human_size(*size)
                    }));
                    body = body.child(
                        col()
                            .key(kp("preview-text"))
                            .w_full()
                            .grow(1.0)
                            .min_h(0.0)
                            .scroll(rune::ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(
                                col()
                                    .w_full()
                                    .padding(12.0)
                                    .radius(6.0)
                                    .fill(c(&k.bg_recessed))
                                    .border(1.0, c(&k.border_subtle))
                                    .child(
                                        rune::rich(t.clone(), code_spans(s, &p.path, t))
                                            .color(c(&k.text_primary))
                                            .wrap_anywhere()
                                            .selectable(true),
                                    ),
                            ),
                    );
                }
                Some(Preview::Folder { names, total }) => {
                    body = body.child(muted(format!("Folder · {total} items")));
                    let mut list = col().w_full().gap(2.0);
                    for (n, is_dir) in names {
                        list = list.child(
                            text(if *is_dir { format!("{n}/") } else { n.clone() })
                                .color(if *is_dir {
                                    c(&k.folder)
                                } else {
                                    c(&k.text_primary)
                                })
                                .truncate(),
                        );
                    }
                    if *total > names.len() {
                        list = list.child(muted(format!("…and {} more", total - names.len())));
                    }
                    body = body.child(
                        col()
                            .key(kp("preview-folder"))
                            .w_full()
                            .grow(1.0)
                            .min_h(0.0)
                            .scroll(rune::ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(list),
                    );
                }
                Some(Preview::Nothing { why, size }) => {
                    if *size > 0 {
                        body = body.child(muted(human_size(*size)));
                    }
                    body = body.child(muted(why.clone()));
                }
            }
        }
    }
    body
}

/// The pane with its divider, or an empty keyed element when the pane is off.
pub fn pane(s: &App, cx: &Cx<App>) -> El {
    if !s.settings.show_preview {
        return el().key("preview-none");
    }
    let k = &s.theme.tokens;
    let w = s.settings.preview_width.clamp(MIN_W, MAX_W);
    let body = body(s, cx, w, false);
    row()
        .key("preview-pane")
        .h_full()
        .min_h(0.0)
        .child(divider(s))
        .child(
            col()
                .key("preview-panel")
                .role("complementary")
                .label("Preview")
                .w(w)
                .h_full()
                .min_h(0.0)
                .fill(crate::glass::fill(
                    s,
                    &k.bg_secondary,
                    crate::glass::Surface::Chrome,
                ))
                .backdrop_blur(crate::glass::blur(s))
                .child(body),
        )
}

/// The preview text as spans: monospaced, with syntax colours when the language is known.
fn code_spans(s: &App, path: &std::path::Path, text: &str) -> Vec<rune::Span> {
    use trailmix_core::highlight::{Kind, highlight};
    let k = &s.theme.tokens;
    let mut spans = Vec::new();
    let mut at = 0;
    for t in highlight(path, text) {
        if t.start > at {
            spans.push(rune::Span::new(at, t.start).mono().size(12.5));
        }
        let colour = match t.kind {
            Kind::Comment => c(&k.text_muted),
            Kind::Str => c(&k.drive_normal),
            Kind::Number => c(&k.drive_warn),
            Kind::Keyword => c(&k.accent),
        };
        spans.push(
            rune::Span::new(t.start, t.end)
                .mono()
                .size(12.5)
                .color(colour),
        );
        at = t.end;
    }
    if at < text.len() || spans.is_empty() {
        spans.push(rune::Span::new(at, text.len()).mono().size(12.5));
    }
    spans
}

impl App {
    /// Quick Look: the selected item, large, over the list. Space or Escape closes it.
    pub fn toggle_quick_look(&mut self) {
        if self.quick_look {
            self.quick_look = false;
            return;
        }
        if !matches!(self.explorer.active().selected_paths().as_slice(), [_]) {
            self.notice = Some("Select one item to look at".into());
            return;
        }
        self.quick_look = true;
    }
}

/// The Quick Look window, or an empty keyed element when it is closed.
pub fn quick_look(s: &App, cx: &Cx<App>, window: (f32, f32)) -> El {
    if !s.quick_look {
        return el().key("ql-none");
    }
    let k = &s.theme.tokens;
    let w = (window.0 - 64.0).clamp(280.0, 820.0);
    let h = (window.1 - 96.0).clamp(240.0, 700.0);
    let panel = col()
        .key("quick-look")
        .role("dialog")
        .label("Quick Look")
        .absolute((window.0 - w) / 2.0, (window.1 - h) / 2.0)
        .w(w)
        .h(h)
        .radius(10.0)
        .fill(crate::glass::fill(
            s,
            &k.bg_elevated,
            crate::glass::Surface::Elevated,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .child(body(s, cx, w - 32.0, true));
    crate::overlays::scrim(s, "ql-layer", window)
        .modal(true, |s: &mut App| s.quick_look = false)
        .child(crate::glass::float(s, panel, 10.0, w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_spans_cover_the_whole_text_without_gaps_or_overlap() {
        let app = App::new(std::env::temp_dir(), trailmix_settings::Settings::default());
        let src = "fn main() { let n = 1; // x\n    println!(\"hi é\"); }";
        let spans = code_spans(&app, std::path::Path::new("m.rs"), src);
        let mut at = 0;
        for sp in &spans {
            assert_eq!(sp.start as usize, at, "gap or overlap before {at}");
            at = sp.end as usize;
        }
        assert_eq!(at, src.len());
        assert!(
            spans.iter().any(|s| s.color.is_some()),
            "something is coloured"
        );
    }
}
