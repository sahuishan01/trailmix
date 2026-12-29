//! Details for the Properties panel. Sizing a big folder takes a while, so `describe` reports
//! early with what a single `stat` gives, then keeps updating the totals until it is done.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    /// The name, or "3 items".
    pub title: String,
    /// The folder containing it (single item only).
    pub location: Option<String>,
    pub kind: String,
    /// Total bytes of files inside, symlinks not followed.
    pub size: u64,
    /// Files and folders inside (for a folder or a selection of folders).
    pub items: u64,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub read_only: bool,
    pub link_target: Option<String>,
    /// Entries that could not be read (permissions, races with deletion).
    pub unreadable: u64,
    /// For a single folder: what takes the room, biggest first (name, bytes, is folder). Only the
    /// largest `BREAKDOWN_LIMIT`; `breakdown_more` counts the rest.
    pub breakdown: Vec<(String, u64, bool)>,
    pub breakdown_more: u64,
    /// False while totals are still being counted.
    pub done: bool,
}

/// Most entries listed in the size breakdown of a folder.
pub const BREAKDOWN_LIMIT: usize = 8;

fn top_slots(slots: &[(String, u64, bool)]) -> Vec<(String, u64, bool)> {
    // Track only the top `BREAKDOWN_LIMIT` indices in a single O(N) scan — avoids cloning and
    // full-sorting up to 100k Strings every 60 ms.
    let cmp_idx = |&a: &usize, &b: &usize| {
        slots[b]
            .1
            .cmp(&slots[a].1)
            .then_with(|| slots[a].0.cmp(&slots[b].0))
    };
    let mut best: Vec<usize> = Vec::with_capacity(BREAKDOWN_LIMIT + 1);
    for i in 0..slots.len() {
        if best.len() < BREAKDOWN_LIMIT {
            best.push(i);
            best.sort_by(cmp_idx);
        } else if cmp_idx(&i, best.last().unwrap()) == std::cmp::Ordering::Less {
            best[BREAKDOWN_LIMIT - 1] = i;
            best.sort_by(cmp_idx);
        }
    }
    best.into_iter().map(|i| slots[i].clone()).collect()
}

fn kind_of(path: &std::path::Path, meta: &fs::Metadata) -> String {
    if meta.file_type().is_symlink() {
        "Link".into()
    } else if meta.is_dir() {
        "Folder".into()
    } else {
        match path.extension().map(|e| e.to_string_lossy().to_uppercase()) {
            Some(e) if !e.is_empty() => format!("{e} file"),
            _ => "File".into(),
        }
    }
}

/// Describes `paths`, calling `emit` with the first quick answer, then progress, then the final
/// answer (`done`). Stops early, without a final `done`, when `cancel` is set.
pub fn describe(paths: &[PathBuf], cancel: &AtomicBool, emit: &mut dyn FnMut(&Details)) {
    let mut d = Details {
        title: if paths.len() == 1 {
            paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| paths[0].to_string_lossy().into_owned())
        } else {
            format!("{} items", paths.len())
        },
        ..Default::default()
    };
    if let [one] = paths {
        d.location = one.parent().map(|p| p.display().to_string());
        if let Ok(m) = fs::symlink_metadata(one) {
            // A failure to read the metadata is counted by the walk below.
            d.kind = kind_of(one, &m);
            d.created = m.created().ok();
            d.modified = m.modified().ok();
            d.read_only = m.permissions().readonly();
            if m.file_type().is_symlink() {
                d.link_target = fs::read_link(one).ok().map(|t| t.display().to_string());
            }
        }
    } else {
        d.kind = "Multiple items".into();
    }
    emit(&d);

    // For one folder, every item inside it gets a slot, and everything found below it adds to
    // its top-level ancestor's slot: that is the breakdown.
    let single_dir = match paths {
        [one] => fs::symlink_metadata(one).is_ok_and(|m| m.is_dir()),
        _ => false,
    };
    let mut slots: Vec<(String, u64, bool)> = Vec::new();
    let mut stack: Vec<(PathBuf, Option<usize>, bool)> =
        paths.iter().map(|p| (p.clone(), None, true)).collect();
    let mut last = Instant::now();
    while let Some((p, slot, is_root)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(m) = fs::symlink_metadata(&p) else {
            d.unreadable += 1;
            continue;
        };
        if !is_root {
            d.items += 1;
        }
        if m.is_dir() {
            match fs::read_dir(&p) {
                Ok(rd) => {
                    let top = single_dir && slot.is_none();
                    for e in rd.flatten() {
                        let child_slot = if top {
                            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                            slots.push((e.file_name().to_string_lossy().into_owned(), 0, is_dir));
                            Some(slots.len() - 1)
                        } else {
                            slot
                        };
                        stack.push((e.path(), child_slot, false));
                    }
                }
                Err(_) => d.unreadable += 1,
            }
        } else if m.is_file() {
            d.size += m.len();
            if let Some(i) = slot {
                slots[i].1 += m.len();
            }
        }
        if last.elapsed().as_millis() >= 60 {
            d.breakdown = top_slots(&slots);
            d.breakdown_more = slots.len().saturating_sub(d.breakdown.len()) as u64;
            emit(&d);
            last = Instant::now();
        }
    }
    d.breakdown = top_slots(&slots);
    d.breakdown_more = slots.len().saturating_sub(d.breakdown.len()) as u64;
    d.done = true;
    emit(&d);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trailmix-props-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn run(paths: &[PathBuf]) -> (Vec<Details>, Details) {
        let mut seen = Vec::new();
        describe(paths, &AtomicBool::new(false), &mut |d| {
            seen.push(d.clone())
        });
        let last = seen.last().unwrap().clone();
        (seen, last)
    }

    #[test]
    fn a_file() {
        let d = scratch("file");
        fs::write(d.join("a.txt"), "hello").unwrap();
        let (seen, last) = run(&[d.join("a.txt")]);
        assert!(
            !seen[0].done && seen[0].kind == "TXT file",
            "the first answer comes before the walk"
        );
        assert_eq!(
            (last.title.as_str(), last.size, last.items, last.done),
            ("a.txt", 5, 0, true)
        );
        assert_eq!(last.location.as_deref(), Some(d.to_str().unwrap()));
        assert!(last.modified.is_some());
    }

    #[test]
    fn a_folder_counts_files_and_folders_inside_but_not_itself() {
        let d = scratch("folder");
        fs::create_dir_all(d.join("f/sub/deep")).unwrap();
        fs::write(d.join("f/a"), "12").unwrap();
        fs::write(d.join("f/sub/b"), "345").unwrap();
        let (_, last) = run(&[d.join("f")]);
        assert_eq!(
            (last.kind.as_str(), last.size, last.items),
            ("Folder", 5, 4)
        ); // a, sub, b, deep
    }

    #[test]
    fn a_folder_lists_what_takes_the_room_biggest_first() {
        let d = scratch("breakdown");
        fs::create_dir_all(d.join("f/big/deep")).unwrap();
        fs::write(d.join("f/big/deep/x"), vec![0u8; 900]).unwrap();
        fs::write(d.join("f/small.txt"), "12").unwrap();
        fs::write(d.join("f/mid.bin"), vec![0u8; 100]).unwrap();
        let (_, last) = run(&[d.join("f")]);
        assert_eq!(
            last.breakdown,
            vec![
                ("big".to_string(), 900, true),
                ("mid.bin".to_string(), 100, false),
                ("small.txt".to_string(), 2, false)
            ]
        );
        assert_eq!(last.breakdown_more, 0);
        // A selection of several items is just a total.
        let (_, last) = run(&[d.join("f/mid.bin"), d.join("f/small.txt")]);
        assert!(last.breakdown.is_empty());
    }

    #[test]
    fn several_items_add_up() {
        let d = scratch("multi");
        fs::write(d.join("a"), "1234").unwrap();
        fs::create_dir_all(d.join("dir")).unwrap();
        fs::write(d.join("dir/b"), "56").unwrap();
        let (_, last) = run(&[d.join("a"), d.join("dir")]);
        assert_eq!(
            (last.title.as_str(), last.size, last.items, last.location),
            ("2 items", 6, 1, None)
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_described_not_followed() {
        let d = scratch("links");
        fs::write(d.join("real"), "xxxxxxxxxx").unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join("link")).unwrap();
        std::os::unix::fs::symlink(&d, d.join("loop")).unwrap();
        let (_, last) = run(&[d.join("link")]);
        assert_eq!(
            (last.kind.as_str(), last.size),
            ("Link", 0),
            "a link has no size of its own"
        );
        assert_eq!(
            last.link_target.as_deref(),
            Some(d.join("real").to_str().unwrap())
        );
        let (_, last) = run(std::slice::from_ref(&d));
        assert_eq!(last.size, 10, "the loop and the link add nothing");
        assert!(last.done);
    }

    #[test]
    fn a_missing_item_is_counted_not_a_panic() {
        let (_, last) = run(&[PathBuf::from("/definitely/not/here")]);
        assert_eq!((last.unreadable, last.done), (1, true));
    }

    #[test]
    fn cancelling_stops_without_a_final_answer() {
        let d = scratch("cancel");
        for i in 0..50 {
            fs::write(d.join(format!("f{i}")), "x").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        describe(std::slice::from_ref(&d), &cancel, &mut |x| {
            seen.push(x.clone());
            cancel.store(true, Ordering::Relaxed);
        });
        assert!(seen.iter().all(|x| !x.done));
    }

    #[test]
    fn missing_root_does_not_undercount_other_roots_items() {
        let d = scratch("missing-root");
        fs::write(d.join("one.txt"), "a").unwrap();
        fs::write(d.join("two.txt"), "bb").unwrap();
        let (_, last) = run(&[PathBuf::from("/definitely/not/here"), d]);
        assert_eq!(last.unreadable, 1);
        assert_eq!(last.items, 2);
        assert_eq!(last.size, 3);
        assert!(last.done);
    }
}
