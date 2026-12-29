//! The Trailmix icon, drawn from a theme.
//!
//! A folder with a trail winding across it, ending in a marker: the folder is the app, the
//! trail is the path you walk, and the dots are the "mix". The artwork is a handful of shapes
//! (below) rendered two ways from the same numbers: an anti-aliased bitmap for the window and
//! taskbar, and an SVG for the repository and web. Colours come from the active theme, so the
//! icon always matches the app.

use trailmix_theme::{Hex, Theme};

/// The three colours the icon uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// The rounded tile behind everything.
    pub tile: [u8; 3],
    /// The folder.
    pub folder: [u8; 3],
    /// The trail and its dots (cut out of the folder, so it reads as the tile colour).
    pub trail: [u8; 3],
}

fn rgb(h: &Hex) -> [u8; 3] {
    let s = h.0.trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(s.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    [v(0), v(2), v(4)]
}

impl Palette {
    /// Tile in the accent, folder in the colour meant to sit on the accent, trail cut through.
    pub fn of(theme: &Theme) -> Palette {
        let k = &theme.tokens;
        Palette {
            tile: rgb(&k.accent),
            folder: rgb(&k.accent_text),
            trail: rgb(&k.accent),
        }
    }
}

// ---- the artwork, in a 0..1 square

/// `(x0, y0, x1, y1, corner radius)`.
type Rect = (f32, f32, f32, f32, f32);
const TILE: Rect = (0.0, 0.0, 1.0, 1.0, 0.225);
const TAB: Rect = (0.17, 0.215, 0.49, 0.40, 0.045);
const BODY: Rect = (0.17, 0.32, 0.83, 0.79, 0.075);
/// The trail: a cubic Bézier, stroked.
const TRAIL: [(f32, f32); 4] = [(0.29, 0.66), (0.43, 0.38), (0.55, 0.88), (0.71, 0.52)];
const TRAIL_W: f32 = 0.048;
/// Marker dots `(x, y, radius)`: where you started, and where you are.
const DOTS: [(f32, f32, f32); 2] = [(0.29, 0.66, 0.042), (0.71, 0.52, 0.062)];

fn round_rect_dist(r: Rect, x: f32, y: f32) -> f32 {
    let (x0, y0, x1, y1, rad) = r;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - rad, (y1 - y0) / 2.0 - rad);
    let (dx, dy) = ((x - cx).abs() - hx, (y - cy).abs() - hy);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - rad
}

fn bezier(t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let [p0, p1, p2, p3] = TRAIL;
    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    (
        w[0] * p0.0 + w[1] * p1.0 + w[2] * p2.0 + w[3] * p3.0,
        w[0] * p0.1 + w[1] * p1.1 + w[2] * p2.1 + w[3] * p3.1,
    )
}

/// True when `(x, y)` lies inside the trail stroke (squared-distance check, no `sqrt` per sample).
fn on_trail_curve(x: f32, y: f32) -> bool {
    static SAMPLES: std::sync::OnceLock<[(f32, f32); 49]> = std::sync::OnceLock::new();
    // Far from the curve's control box nothing can touch it: skip the sampling.
    if !(0.2..=0.8).contains(&x) || !(0.3..=0.95).contains(&y) {
        return false;
    }
    let pts = SAMPLES.get_or_init(|| std::array::from_fn(|i| bezier(i as f32 / 48.0)));
    let r_sq = (TRAIL_W * 0.5) * (TRAIL_W * 0.5);
    pts.iter().any(|&(bx, by)| {
        let (dx, dy) = (x - bx, y - by);
        dx * dx + dy * dy <= r_sq
    })
}

/// The colour at a point, with coverage 0 or 1 (the caller supersamples for smooth edges).
fn sample(p: &Palette, x: f32, y: f32) -> Option<[u8; 3]> {
    if round_rect_dist(TILE, x, y) > 0.0 {
        return None;
    }
    let on_folder = round_rect_dist(BODY, x, y) <= 0.0 || round_rect_dist(TAB, x, y) <= 0.0;
    if !on_folder {
        return Some(p.tile);
    }
    let on_trail = on_trail_curve(x, y)
        || DOTS.iter().any(|&(cx, cy, r)| {
            let (dx, dy) = (x - cx, y - cy);
            dx * dx + dy * dy <= r * r
        });
    Some(if on_trail { p.trail } else { p.folder })
}

/// Renders `size`×`size` straight-alpha RGBA, 4×4 supersampled.
pub fn render(p: &Palette, size: u32) -> Vec<u8> {
    const S: u32 = 4;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (mut sum, mut hit) = ([0u32; 3], 0u32);
            for sy in 0..S {
                for sx in 0..S {
                    let x = (px * S + sx) as f32 / (size * S) as f32 + 0.5 / (size * S) as f32;
                    let y = (py * S + sy) as f32 / (size * S) as f32 + 0.5 / (size * S) as f32;
                    if let Some(c) = sample(p, x, y) {
                        hit += 1;
                        for (s, v) in sum.iter_mut().zip(c) {
                            *s += v as u32;
                        }
                    }
                }
            }
            if hit == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let a = (hit * 255 + S * S / 2) / (S * S);
                out.extend(sum.iter().map(|s| (s / hit) as u8));
                out.push(a as u8);
            }
        }
    }
    out
}

// ---- encoders (no dependencies)

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend(kind);
    out.extend(data);
    let crc = crc32(&out[start..]);
    out.extend(crc.to_be_bytes());
}

/// A PNG of straight RGBA bytes (uncompressed deflate: a few hundred KB at 256 px, which is
/// fine for an icon and keeps this crate dependency-free).
pub fn png(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    assert_eq!(rgba.len(), (w * h * 4) as usize);
    let mut raw = Vec::with_capacity(rgba.len() + h as usize);
    if w > 0 && h > 0 {
        for row in rgba.chunks((w * 4) as usize) {
            raw.push(0);
            raw.extend(row);
        }
    }
    let mut z = vec![0x78, 0x01];
    if raw.is_empty() {
        z.extend([1, 0, 0, 0xff, 0xff]);
    } else {
        let mut blocks = raw.chunks(65_535).peekable();
        while let Some(b) = blocks.next() {
            z.push(u8::from(blocks.peek().is_none()));
            z.extend((b.len() as u16).to_le_bytes());
            z.extend((!(b.len() as u16)).to_le_bytes());
            z.extend(b);
        }
    }
    let (mut a, mut s2) = (1u32, 0u32);
    for &b in &raw {
        a = (a + b as u32) % 65_521;
        s2 = (s2 + a) % 65_521;
    }
    z.extend(((s2 << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The icon as a PNG at `size` px.
pub fn icon_png(theme: &Theme, size: u32) -> Vec<u8> {
    png(&render(&Palette::of(theme), size), size, size)
}

/// A Windows `.ico` holding PNG images of the given sizes (each at most 256).
pub fn ico(theme: &Theme, sizes: &[u32]) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = sizes
        .iter()
        .map(|&s| {
            assert!((1..=256).contains(&s), "ico size {s} must be in 1..=256");
            (s, icon_png(theme, s))
        })
        .collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (s, data) in &images {
        out.extend([(*s % 256) as u8, (*s % 256) as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in images {
        out.extend(data);
    }
    out
}

/// The same artwork as an SVG (1024 units square).
pub fn svg(p: &Palette) -> String {
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let u = |v: f32| (v * 1024.0).round();
    let rect = |r: Rect, fill: &str| {
        format!(
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\" fill=\"{fill}\"/>",
            u(r.0),
            u(r.1),
            u(r.2 - r.0),
            u(r.3 - r.1),
            u(r.4)
        )
    };
    let [p0, p1, p2, p3] = TRAIL;
    let mut s = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1024 1024\" role=\"img\" aria-label=\"Trailmix\">\n",
    );
    s += &format!("  {}\n", rect(TILE, &hex(p.tile)));
    s += &format!("  {}\n", rect(TAB, &hex(p.folder)));
    s += &format!("  {}\n", rect(BODY, &hex(p.folder)));
    s += &format!(
        "  <path d=\"M{} {} C{} {} {} {} {} {}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\" stroke-linecap=\"round\"/>\n",
        u(p0.0),
        u(p0.1),
        u(p1.0),
        u(p1.1),
        u(p2.0),
        u(p2.1),
        u(p3.0),
        u(p3.1),
        hex(p.trail),
        u(TRAIL_W)
    );
    for (x, y, r) in DOTS {
        s += &format!(
            "  <circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\"/>\n",
            u(x),
            u(y),
            u(r),
            hex(p.trail)
        );
    }
    s + "</svg>\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(buf: &[u8], size: u32, x: f32, y: f32) -> [u8; 4] {
        let i = (((y * size as f32) as u32 * size + (x * size as f32) as u32) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn draws_the_tile_folder_and_trail_in_the_themes_colours() {
        let t = Theme::dark();
        let p = Palette::of(&t);
        let img = render(&p, 128);
        let px = |x, y| at(&img, 128, x, y);
        assert_eq!(px(0.0, 0.0)[3], 0, "corners are transparent");
        assert_eq!(px(0.5, 0.95), [p.tile[0], p.tile[1], p.tile[2], 255]);
        assert_eq!(px(0.25, 0.5), [p.folder[0], p.folder[1], p.folder[2], 255]);
        assert_eq!(px(0.71, 0.52)[..3], p.trail, "the marker dot");
    }

    #[test]
    fn every_builtin_theme_gives_a_distinct_icon() {
        let all: Vec<_> = Theme::builtin().iter().map(|t| icon_png(t, 64)).collect();
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j]);
            }
        }
    }

    #[test]
    fn png_and_ico_have_valid_framing() {
        let t = Theme::light();
        let p = icon_png(&t, 32);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[p.len() - 8..p.len() - 4], b"IEND");
        let i = ico(&t, &[16, 32, 256]);
        assert_eq!(&i[..6], &[0, 0, 1, 0, 3, 0]);
        // The third entry (256 px) is stored as 0 in the 1-byte size field.
        assert_eq!(i[6 + 32], 0);
        let off = u32::from_le_bytes(i[6 + 12..6 + 16].try_into().unwrap()) as usize;
        assert_eq!(&i[off..off + 4], b"\x89PNG");
        let empty = png(&[], 0, 0);
        assert_eq!(&empty[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn svg_mentions_the_theme_colours() {
        let p = Palette::of(&Theme::sand());
        let s = svg(&p);
        assert!(s.contains("#d97706") && s.contains("#ffffff") && s.starts_with("<svg"));
    }
}
