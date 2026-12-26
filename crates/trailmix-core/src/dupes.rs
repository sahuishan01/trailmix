//! Finds files with identical content under a folder: group by size, then by a hash of the
//! first 64 KiB, then by a full SHA-256, so only files that could really match are read in full.
//! Read-only: nothing here changes or deletes anything.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Files this size or smaller are skipped (empty files are all "equal" and not worth listing).
const MIN_SIZE: u64 = 1;
/// The longest list of groups returned; the largest waste comes first.
const MAX_GROUPS: usize = 500;
const HEAD: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// Size of each copy in bytes.
    pub size: u64,
    /// Two or more identical files, in path order.
    pub files: Vec<PathBuf>,
}

impl Group {
    /// Bytes freed by keeping one copy.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Listing,
    Hashing,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub files_seen: u64,
    pub candidates: u64,
}

fn hash_file(path: &Path, limit: Option<usize>, cancel: &AtomicBool) -> Option<[u8; 32]> {
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let want = buf.len().min(left);
        let n = f.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        left -= n;
    }
    Some(h.finalize().into())
}

/// Scans `root`. Symlinks are not followed. Returns `None` when cancelled.
pub fn find(
    root: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Option<Vec<Group>> {
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut stack = vec![root.to_path_buf()];
    let mut p = Progress::default();
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                let Ok(m) = e.metadata() else { continue };
                if m.len() >= MIN_SIZE {
                    by_size.entry(m.len()).or_default().push(e.path());
                }
                p.files_seen += 1;
                if p.files_seen % 512 == 0 {
                    progress(p);
                }
            }
        }
    }
    by_size.retain(|_, v| v.len() > 1);
    p.phase = Phase::Hashing;
    p.candidates = by_size.values().map(|v| v.len() as u64).sum();
    progress(p);

    let mut groups = Vec::new();
    for (size, files) in by_size {
        let mut by_head: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
        for f in files {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(h) = hash_file(&f, Some(HEAD), cancel) {
                by_head.entry(h).or_default().push(f);
            }
        }
        for (_, same_head) in by_head.into_iter().filter(|(_, v)| v.len() > 1) {
            let mut by_full: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
            for f in same_head {
                if size as usize <= HEAD {
                    // The head hash already covered the whole file.
                    by_full.entry([0; 32]).or_default().push(f);
                } else if let Some(h) = hash_file(&f, None, cancel) {
                    by_full.entry(h).or_default().push(f);
                } else if cancel.load(Ordering::Relaxed) {
                    return None;
                }
            }
            for (_, mut files) in by_full.into_iter().filter(|(_, v)| v.len() > 1) {
                files.sort();
                groups.push(Group { size, files });
            }
        }
    }
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then_with(|| a.files.cmp(&b.files))
    });
    groups.truncate(MAX_GROUPS);
    Some(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trailmix-dupes-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn run(d: &Path) -> Vec<Group> {
        find(d, &AtomicBool::new(false), &mut |_| {}).unwrap()
    }

    #[test]
    fn identical_files_group_and_near_misses_do_not() {
        let d = scratch("basic");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("a.txt"), "hello world").unwrap();
        fs::write(d.join("sub/b.txt"), "hello world").unwrap();
        fs::write(d.join("c.txt"), "hello w0rld").unwrap(); // same size, different content
        fs::write(d.join("empty1"), "").unwrap();
        fs::write(d.join("empty2"), "").unwrap();
        let g = run(&d);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].files, vec![d.join("a.txt"), d.join("sub/b.txt")]);
        assert_eq!(g[0].wasted(), 11);
    }

    #[test]
    fn large_files_that_differ_only_after_the_head_are_told_apart() {
        let d = scratch("big");
        let mut a = vec![7u8; HEAD + 1000];
        let b = a.clone();
        *a.last_mut().unwrap() = 8;
        fs::write(d.join("a"), &a).unwrap();
        fs::write(d.join("b"), &b).unwrap();
        fs::write(d.join("c"), &b).unwrap();
        let g = run(&d);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].files, vec![d.join("b"), d.join("c")]);
    }

    #[test]
    fn cancelling_returns_nothing() {
        let d = scratch("cancel");
        fs::write(d.join("a"), "x").unwrap();
        fs::write(d.join("b"), "x").unwrap();
        assert!(find(&d, &AtomicBool::new(true), &mut |_| {}).is_none());
    }

    #[test]
    fn empty_group_wasted_is_zero() {
        let g = Group {
            size: 100,
            files: vec![],
        };
        assert_eq!(g.wasted(), 0);
    }
}
