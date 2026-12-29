use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// Stable identity of a directory entry: a hash of its full path. It survives refreshes so the
/// UI can keep selection and focus when a listing is rebuilt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(pub u64);

impl EntryId {
    pub fn of(path: &Path) -> EntryId {
        // FNV-1a over the path's bytes: deterministic across runs, unlike `DefaultHasher`.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in path.as_os_str().as_encoded_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        EntryId(h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    /// A symlink or junction that could not be resolved, or points at something else.
    Other,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: EntryId,
    pub path: PathBuf,
    /// Lossy display name; use `path` for any filesystem access.
    pub name: String,
    pub kind: EntryKind,
    pub is_symlink: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, Default)]
pub struct ListOptions {
    pub show_hidden: bool,
}

/// What went wrong while listing, without failing the whole listing.
#[derive(Debug, Default)]
pub struct ListReport {
    /// Entries that could not be read (permissions, race with deletion).
    pub skipped: usize,
}

fn is_hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = name;
        meta.file_attributes() & 0x2 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        name.starts_with('.')
    }
}

/// Lists `dir`, calling `sink` with chunks of at most `chunk` entries so a caller can stream
/// them to the UI. Symlinks are never followed for traversal: `kind` reports what a link points
/// at, but the listing is always one level, so link cycles cannot recurse.
pub fn list_dir(
    dir: &Path,
    opts: &ListOptions,
    chunk: usize,
    sink: impl FnMut(Vec<Entry>),
) -> std::io::Result<ListReport> {
    let never = AtomicBool::new(false);
    list_dir_cancellable(dir, opts, chunk, &never, sink)
}

/// Like [`list_dir`], stopping promptly when `cancel` is set to `true`.
pub fn list_dir_cancellable(
    dir: &Path,
    opts: &ListOptions,
    chunk: usize,
    cancel: &AtomicBool,
    mut sink: impl FnMut(Vec<Entry>),
) -> std::io::Result<ListReport> {
    let chunk = chunk.max(1);
    let mut report = ListReport::default();
    let mut batch = Vec::with_capacity(chunk);
    for item in std::fs::read_dir(dir)? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(report);
        }
        let Ok(item) = item else {
            report.skipped += 1;
            continue;
        };
        let path = item.path();
        let Ok(link_meta) = std::fs::symlink_metadata(&path) else {
            report.skipped += 1;
            continue;
        };
        let is_symlink = link_meta.file_type().is_symlink();
        // For links, describe the target when it resolves; a broken link is `Other`.
        let meta = if is_symlink {
            std::fs::metadata(&path).ok()
        } else {
            Some(link_meta.clone())
        };
        let name = item.file_name().to_string_lossy().into_owned();
        let hidden = is_hidden(&name, &link_meta);
        if hidden && !opts.show_hidden {
            continue;
        }
        let (kind, size, modified) = match &meta {
            Some(m) if m.is_dir() => (EntryKind::Dir, 0, m.modified().ok()),
            Some(m) if m.is_file() => (EntryKind::File, m.len(), m.modified().ok()),
            Some(m) => (EntryKind::Other, 0, m.modified().ok()),
            None => (EntryKind::Other, 0, None),
        };
        batch.push(Entry {
            id: EntryId::of(&path),
            path,
            name,
            kind,
            is_symlink,
            hidden,
            size,
            modified,
        });
        if batch.len() >= chunk {
            if cancel.load(Ordering::Relaxed) {
                return Ok(report);
            }
            sink(std::mem::replace(&mut batch, Vec::with_capacity(chunk)));
        }
    }
    if !batch.is_empty() && !cancel.load(Ordering::Relaxed) {
        sink(batch);
    }
    Ok(report)
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;
    pub fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trailmix-core-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::scratch;
    use super::*;

    fn all(dir: &Path, opts: &ListOptions, chunk: usize) -> (Vec<Entry>, usize) {
        let mut out = Vec::new();
        let mut chunks = 0;
        list_dir(dir, opts, chunk, |c| {
            assert!(c.len() <= chunk);
            chunks += 1;
            out.extend(c)
        })
        .unwrap();
        (out, chunks)
    }

    #[test]
    fn lists_files_and_dirs_with_sizes() {
        let d = scratch("basic");
        std::fs::write(d.join("a.txt"), b"hello").unwrap();
        std::fs::create_dir(d.join("sub")).unwrap();
        let (mut e, _) = all(&d, &ListOptions::default(), 100);
        e.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(e.len(), 2);
        assert_eq!(
            (e[0].name.as_str(), e[0].kind, e[0].size),
            ("a.txt", EntryKind::File, 5)
        );
        assert_eq!((e[1].name.as_str(), e[1].kind), ("sub", EntryKind::Dir));
    }

    #[test]
    fn streams_in_chunks() {
        let d = scratch("chunks");
        for i in 0..25 {
            std::fs::write(d.join(format!("f{i}")), b"").unwrap();
        }
        let (e, chunks) = all(&d, &ListOptions::default(), 10);
        assert_eq!((e.len(), chunks), (25, 3));
    }

    #[cfg(unix)]
    #[test]
    fn hidden_files_follow_the_option() {
        let d = scratch("hidden");
        std::fs::write(d.join(".secret"), b"").unwrap();
        std::fs::write(d.join("seen"), b"").unwrap();
        assert_eq!(all(&d, &ListOptions::default(), 10).0.len(), 1);
        assert_eq!(all(&d, &ListOptions { show_hidden: true }, 10).0.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycles_do_not_recurse_and_broken_links_are_other() {
        let d = scratch("links");
        std::os::unix::fs::symlink(&d, d.join("loop")).unwrap();
        std::os::unix::fs::symlink(d.join("missing"), d.join("broken")).unwrap();
        let (e, _) = all(&d, &ListOptions::default(), 10);
        assert_eq!(e.len(), 2);
        let broken = e.iter().find(|x| x.name == "broken").unwrap();
        assert!(broken.is_symlink && broken.kind == EntryKind::Other);
        let lp = e.iter().find(|x| x.name == "loop").unwrap();
        assert!(lp.is_symlink && lp.kind == EntryKind::Dir);
    }

    #[test]
    fn ids_are_stable_and_distinct() {
        let d = scratch("ids");
        std::fs::write(d.join("x"), b"").unwrap();
        std::fs::write(d.join("y"), b"").unwrap();
        let a = all(&d, &ListOptions::default(), 10).0;
        let b = all(&d, &ListOptions::default(), 10).0;
        for x in &a {
            assert!(b.iter().any(|y| y.id == x.id && y.path == x.path));
        }
        assert_ne!(a[0].id, a[1].id);
    }

    #[test]
    fn missing_dir_is_an_error_not_a_panic() {
        assert!(
            list_dir(
                Path::new("/definitely/not/here"),
                &ListOptions::default(),
                10,
                |_| {}
            )
            .is_err()
        );
    }
}
