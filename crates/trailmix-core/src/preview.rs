//! What the preview pane shows for one path. Reads are small and bounded: at most
//! `TEXT_LIMIT` bytes of a file are ever read, and nothing is executed or decoded here.
//! Images are only identified by name and size; the app decodes them (with its own limits).

use crate::kind::{Category, category_of_name};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Most bytes of a text file that are read and shown.
pub const TEXT_LIMIT: usize = 64 * 1024;
/// Images larger than this are described, not decoded.
pub const IMAGE_LIMIT: u64 = 32 * 1024 * 1024;
/// Most folder entries listed.
pub const FOLDER_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub enum Preview {
    /// A folder: its first entries (folders first) and the total count.
    Folder {
        names: Vec<(String, bool)>,
        total: usize,
    },
    Text {
        text: String,
        /// The file is longer than what is shown.
        truncated: bool,
        size: u64,
    },
    Image {
        path: PathBuf,
        size: u64,
    },
    /// A page of a PDF, already drawn to a PNG by the app.
    Pdf {
        png: PathBuf,
        /// Zero-based page shown, and how many there are.
        page: usize,
        pages: usize,
        size: u64,
    },
    /// No safe preview (binary, too large, unreadable...): the reason is shown.
    Nothing {
        why: String,
        size: u64,
    },
}

pub fn preview(path: &Path) -> Preview {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            return Preview::Nothing {
                why: format!("Cannot read: {e}"),
                size: 0,
            };
        }
    };
    if meta.is_dir() {
        return folder(path);
    }
    let size = meta.len();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if category_of_name(&name) == Category::Image
        && !name
            .rsplit('.')
            .next()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ico"))
    {
        return if size > IMAGE_LIMIT {
            Preview::Nothing {
                why: "Image is too large to preview".into(),
                size,
            }
        } else {
            Preview::Image {
                path: path.to_path_buf(),
                size,
            }
        };
    }
    if !meta.is_file() {
        return Preview::Nothing {
            why: "Not a regular file".into(),
            size,
        };
    }
    let mut buf = Vec::with_capacity(TEXT_LIMIT.min(size as usize) + 4);
    let read =
        std::fs::File::open(path).and_then(|f| f.take(TEXT_LIMIT as u64).read_to_end(&mut buf));
    if let Err(e) = read {
        return Preview::Nothing {
            why: format!("Cannot read: {e}"),
            size,
        };
    }
    let truncated = size > buf.len() as u64;
    match as_text(&buf, truncated) {
        Some(text) => Preview::Text {
            text,
            truncated,
            size,
        },
        None if buf.is_empty() => Preview::Nothing {
            why: "Empty file".into(),
            size,
        },
        None => Preview::Nothing {
            why: "No preview for this kind of file".into(),
            size,
        },
    }
}

/// `Some` only for text: no NUL bytes and valid UTF-8 (a multi-byte character cut by the
/// read limit is dropped rather than counted as invalid).
fn as_text(buf: &[u8], truncated: bool) -> Option<String> {
    if buf.is_empty() || buf.contains(&0) {
        return None;
    }
    match std::str::from_utf8(buf) {
        Ok(s) => Some(s.to_string()),
        Err(e) if truncated && e.error_len().is_none() => {
            Some(String::from_utf8_lossy(&buf[..e.valid_up_to()]).into_owned())
        }
        Err(_) => None,
    }
}

fn trim_folder(names: &mut Vec<(String, bool)>) {
    names.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    names.truncate(FOLDER_LIMIT);
}

fn folder(path: &Path) -> Preview {
    let mut names: Vec<(String, bool)> = Vec::new();
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            total += 1;
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            names.push((e.file_name().to_string_lossy().into_owned(), is_dir));
            if names.len() >= FOLDER_LIMIT * 4 {
                trim_folder(&mut names);
            }
        }
    }
    trim_folder(&mut names);
    Preview::Folder { names, total }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tm-preview-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn text_is_shown_and_long_text_is_cut() {
        let d = dir("text");
        std::fs::write(d.join("a.txt"), "héllo\nworld").unwrap();
        assert!(
            matches!(preview(&d.join("a.txt")), Preview::Text { text, truncated: false, .. } if text == "héllo\nworld")
        );
        // Cut in the middle of a 2-byte character: still text.
        let mut big = "a".repeat(TEXT_LIMIT - 1);
        big.push('é');
        big.push_str("tail");
        std::fs::write(d.join("big.txt"), &big).unwrap();
        match preview(&d.join("big.txt")) {
            Preview::Text {
                text, truncated, ..
            } => {
                assert!(truncated);
                assert_eq!(text.len(), TEXT_LIMIT - 1);
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn binary_empty_and_missing_are_not_previewed() {
        let d = dir("bin");
        std::fs::write(d.join("b.dat"), [1u8, 0, 2, 3]).unwrap();
        std::fs::write(d.join("e.txt"), "").unwrap();
        assert!(matches!(preview(&d.join("b.dat")), Preview::Nothing { .. }));
        assert!(
            matches!(preview(&d.join("e.txt")), Preview::Nothing { why, .. } if why == "Empty file")
        );
        assert!(matches!(preview(&d.join("nope")), Preview::Nothing { .. }));
    }

    #[test]
    fn images_are_named_not_read_and_folders_list_dirs_first() {
        let d = dir("img");
        std::fs::write(d.join("p.PNG"), [0u8; 10]).unwrap();
        assert!(matches!(
            preview(&d.join("p.PNG")),
            Preview::Image { size: 10, .. }
        ));
        std::fs::create_dir(d.join("zdir")).unwrap();
        std::fs::write(d.join("a.txt"), "x").unwrap();
        match preview(&d) {
            Preview::Folder { names, total } => {
                assert_eq!(total, 3);
                assert_eq!(names[0], ("zdir".to_string(), true));
            }
            p => panic!("{p:?}"),
        }
        std::fs::write(d.join("icon.ICO"), [0u8; 10]).unwrap();
        assert!(!matches!(
            preview(&d.join("icon.ICO")),
            Preview::Image { .. }
        ));
    }

    #[test]
    fn large_folder_keeps_first_alphabetical_entries() {
        let d = dir("many");
        for i in (0..900).rev() {
            std::fs::write(d.join(format!("f_{i:04}.txt")), "").unwrap();
        }
        match preview(&d) {
            Preview::Folder { names, total } => {
                assert_eq!(total, 900);
                assert_eq!(names[0].0, "f_0000.txt");
            }
            p => panic!("{p:?}"),
        }
    }
}
