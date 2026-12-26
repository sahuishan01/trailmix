//! PDF preview: draws one page to a PNG in the cache folder with `hayro` (pure Rust, no
//! unsafe, no system library). The file is only read, never executed, and every limit below
//! keeps a hostile or huge document from costing more than a moment on the preview thread.

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use trailmix_core::preview::Preview;

/// Larger files are described, not opened.
pub const MAX_PDF_BYTES: u64 = 64 * 1024 * 1024;
/// Longest side of the picture in pixels: sharp in the pane and when zoomed, bounded in memory.
const MAX_SIDE: f32 = 1600.0;
/// Rendered pages kept; older ones are deleted.
const KEEP: usize = 40;

pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

fn scale_for(w: f32, hgt: f32) -> Option<f32> {
    if !w.is_finite() || !hgt.is_finite() {
        return None;
    }
    let scale = (MAX_SIDE / w.max(hgt).max(1.0)).min(3.0);
    (scale.is_finite() && scale > 0.0).then_some(scale)
}

fn nothing(why: impl Into<String>, size: u64) -> Preview {
    Preview::Nothing {
        why: why.into(),
        size,
    }
}

/// Page `page` (zero-based, clamped) of the PDF at `path`, drawn into `cache`.
pub fn preview(path: &Path, page: usize, cache: &Path) -> Preview {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return nothing(format!("Cannot read: {e}"), 0),
    };
    let size = meta.len();
    if size > MAX_PDF_BYTES {
        return nothing("PDF is too large to preview", size);
    }
    // A malformed file must cost one preview, never the app.
    let path = path.to_path_buf();
    let cache = cache.to_path_buf();
    let mtime = meta.modified().ok();
    let done = std::panic::catch_unwind(move || render_page(&path, page, &cache, size, mtime));
    done.unwrap_or_else(|_| nothing("This PDF could not be drawn", size))
}

fn render_page(
    path: &Path,
    page: usize,
    cache: &Path,
    size: u64,
    mtime: Option<std::time::SystemTime>,
) -> Preview {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return nothing(format!("Cannot read: {e}"), size),
    };
    let pdf = match Pdf::new(Arc::new(bytes)) {
        Ok(p) => p,
        Err(_) => return nothing("Not a PDF Trailmix can open (it may be encrypted)", size),
    };
    let pages = pdf.pages();
    if pages.is_empty() {
        return nothing("This PDF has no pages", size);
    }
    let page = page.min(pages.len() - 1);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, size, mtime, page).hash(&mut h);
    let png = cache.join(format!("{:016x}.png", h.finish()));
    let shown = |png: PathBuf| Preview::Pdf {
        png,
        page,
        pages: pages.len(),
        size,
    };
    if png.is_file() {
        return shown(png);
    }
    let (w, hgt) = pages[page].render_dimensions();
    let Some(scale) = scale_for(w, hgt) else {
        return nothing("This PDF page has invalid dimensions", size);
    };
    let rendered = render(
        &pages[page],
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let Ok(data) = rendered.into_png() else {
        return nothing("This page could not be drawn", size);
    };
    if std::fs::create_dir_all(cache).is_err() || std::fs::write(&png, data).is_err() {
        return nothing("Could not write the preview", size);
    }
    prune(cache);
    shown(png)
}

/// Deletes the oldest pictures beyond `KEEP`.
fn prune(cache: &Path) {
    let Ok(rd) = std::fs::read_dir(cache) else {
        return;
    };
    let mut files: Vec<_> = rd
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= KEEP {
        return;
    }
    files.sort();
    for (_, p) in &files[..files.len() - KEEP] {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TINY: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>endobj\n4 0 obj<</Length 36>>stream\n0 0 1 rg 10 10 80 40 re f\nendstream\nendobj\n5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]>>endobj\ntrailer<</Root 1 0 R/Size 6>>\n";

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("trailmix-demo-pdf-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_pdf_page_is_drawn_to_a_png_and_reused() {
        let d = scratch("ok");
        let f = d.join("a.pdf");
        std::fs::write(&f, TINY).unwrap();
        let Preview::Pdf {
            png, page, pages, ..
        } = preview(&f, 0, &d.join("cache"))
        else {
            panic!("expected a drawn page");
        };
        assert_eq!((page, pages), (0, 2));
        assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));
        // A page past the end shows the last one.
        let Preview::Pdf { page, .. } = preview(&f, 9, &d.join("cache")) else {
            panic!("expected a drawn page");
        };
        assert_eq!(page, 1);
    }

    #[test]
    fn a_broken_pdf_says_so_instead_of_failing() {
        let d = scratch("bad");
        let f = d.join("b.pdf");
        std::fs::write(&f, "not a pdf at all").unwrap();
        assert!(matches!(
            preview(&f, 0, &d.join("cache")),
            Preview::Nothing { .. }
        ));
    }

    #[test]
    fn huge_pdf_page_stays_within_max_side() {
        let s = scale_for(100_000.0, 100_000.0).unwrap();
        assert!(100_000.0 * s <= MAX_SIDE + 0.01);
        assert_eq!(scale_for(100.0, 100.0), Some(3.0));
        assert_eq!(scale_for(f32::NAN, 100.0), None);
    }
}
