use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use trailmix_core::ops::*;

/// A trash that moves items into a folder, remembering where they came from.
struct FakeTrash {
    dir: PathBuf,
    items: RefCell<Vec<(PathBuf, PathBuf)>>,
}
impl FakeTrash {
    fn new(root: &Path) -> FakeTrash {
        let dir = root.join(".trash");
        fs::create_dir_all(&dir).unwrap();
        FakeTrash {
            dir,
            items: RefCell::new(vec![]),
        }
    }
}
impl TrashBackend for FakeTrash {
    fn trash(&self, path: &Path) -> io::Result<()> {
        let n = self.items.borrow().len();
        let held = self.dir.join(format!("{n}"));
        fs::rename(path, &held)?;
        self.items.borrow_mut().push((path.to_path_buf(), held));
        Ok(())
    }
    fn restore(&self, original: &Path) -> io::Result<()> {
        let mut items = self.items.borrow_mut();
        let i = items
            .iter()
            .rposition(|(o, _)| o == original)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not in trash"))?;
        let (o, held) = items.remove(i);
        fs::rename(held, o)
    }
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("trailmix-ops-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}
fn write(p: &Path, s: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}
fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

struct Harness {
    cancel: AtomicBool,
    trash: FakeTrash,
    answers: RefCell<Vec<Resolution>>,
    asked: RefCell<usize>,
    last_progress: RefCell<Progress>,
}
impl Harness {
    fn new(root: &Path, answers: &[Resolution]) -> Harness {
        Harness {
            cancel: AtomicBool::new(false),
            trash: FakeTrash::new(root),
            answers: RefCell::new(answers.to_vec()),
            asked: RefCell::new(0),
            last_progress: RefCell::new(Progress::default()),
        }
    }
    fn run<R>(&self, f: impl FnOnce(&mut Ctl) -> R) -> R {
        let mut progress = |p: &Progress| *self.last_progress.borrow_mut() = p.clone();
        let mut resolve = |_: &Conflict| {
            *self.asked.borrow_mut() += 1;
            let mut a = self.answers.borrow_mut();
            if a.is_empty() {
                Resolution::Cancel
            } else {
                a.remove(0)
            }
        };
        let mut ctl = Ctl {
            cancel: &self.cancel,
            trash: &self.trash,
            progress: &mut progress,
            resolve: &mut resolve,
        };
        f(&mut ctl)
    }
}

#[test]
fn names_are_validated_for_every_platform() {
    for bad in [
        "",
        "  ",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a:b",
        "what?",
        "star*",
        "tab\tname",
        "trail.",
        "trail ",
        "CON",
        "nul.txt",
        "com1",
    ] {
        assert!(validate_name(bad).is_err(), "{bad:?} should be rejected");
    }
    for good in [
        "a.txt",
        "My Report (final).pdf",
        ".gitignore",
        "日本語.txt",
        "console",
        "a-b_c",
    ] {
        assert!(validate_name(good).is_ok(), "{good:?} should be fine");
    }
}

#[test]
fn unique_paths_count_up_and_keep_the_extension() {
    let d = scratch("unique");
    assert_eq!(unique_path(&d, "a.txt"), d.join("a.txt"));
    write(&d.join("a.txt"), "");
    write(&d.join("a (2).txt"), "");
    assert_eq!(unique_path(&d, "a.txt"), d.join("a (3).txt"));
    write(&d.join(".env"), "");
    assert_eq!(
        unique_path(&d, ".env"),
        d.join(".env (2)"),
        "a leading dot is not an extension"
    );
}

#[test]
fn rename_works_refuses_existing_names_and_undoes() {
    let d = scratch("rename");
    write(&d.join("a.txt"), "A");
    write(&d.join("b.txt"), "B");
    assert!(matches!(
        rename(&d.join("a.txt"), "b.txt"),
        Err(OpError::Invalid(_))
    ));
    assert!(matches!(
        rename(&d.join("a.txt"), "bad/name"),
        Err(OpError::Invalid(_))
    ));
    assert_eq!(
        read(&d.join("b.txt")),
        "B",
        "a refused rename touches nothing"
    );
    let u = rename(&d.join("a.txt"), "c.txt").unwrap();
    assert!(!d.join("a.txt").exists() && read(&d.join("c.txt")) == "A");
    let t = FakeTrash::new(&d);
    undo(&u, &t).unwrap();
    assert_eq!(read(&d.join("a.txt")), "A");
}

#[test]
fn create_dir_picks_free_names_and_undoes() {
    let d = scratch("mkdir");
    let (a, _) = create_dir(&d, "New folder").unwrap();
    let (b, u) = create_dir(&d, "New folder").unwrap();
    assert_eq!(
        (
            a.file_name().unwrap().to_str().unwrap(),
            b.file_name().unwrap().to_str().unwrap()
        ),
        ("New folder", "New folder (2)")
    );
    undo(&u, &FakeTrash::new(&d)).unwrap();
    assert!(!b.exists() && a.exists());
}

#[test]
fn copy_a_tree_reports_progress_and_undo_removes_it() {
    let d = scratch("copy");
    write(&d.join("src/a.txt"), "hello");
    write(&d.join("src/sub/b.txt"), "world!");
    fs::create_dir_all(d.join("dst")).unwrap();
    let h = Harness::new(&d, &[]);
    let undos = h
        .run(|ctl| copy_into(&[d.join("src")], &d.join("dst"), ctl))
        .unwrap();
    assert_eq!(read(&d.join("dst/src/a.txt")), "hello");
    assert_eq!(read(&d.join("dst/src/sub/b.txt")), "world!");
    assert!(d.join("src/a.txt").exists(), "copy leaves the source");
    let p = h.last_progress.borrow();
    assert_eq!((p.bytes_done, p.bytes_total), (11, 11));
    assert_eq!(undos, vec![Undo::RemoveCreated(d.join("dst/src"))]);
    undo(&undos[0], &h.trash).unwrap();
    assert!(!d.join("dst/src").exists());
}

#[test]
fn pasting_a_copy_next_to_the_original_makes_a_numbered_copy_without_asking() {
    let d = scratch("selfcopy");
    write(&d.join("a.txt"), "A");
    let h = Harness::new(&d, &[]);
    h.run(|ctl| copy_into(&[d.join("a.txt")], &d, ctl)).unwrap();
    assert_eq!(read(&d.join("a (2).txt")), "A");
    assert_eq!(*h.asked.borrow(), 0);
}

#[test]
fn conflicts_ask_and_each_answer_does_what_it_says() {
    let d = scratch("conflict");
    write(&d.join("in/f.txt"), "new");
    write(&d.join("out/f.txt"), "old");
    for (answer, expect_out, expect_extra) in [
        (Resolution::Skip, "old", None),
        (Resolution::KeepBoth, "old", Some("new")),
        (Resolution::Replace, "new", None),
    ] {
        write(&d.join("out/f.txt"), "old");
        let _ = fs::remove_file(d.join("out/f (2).txt"));
        let h = Harness::new(&d, &[answer]);
        let undos = h
            .run(|ctl| copy_into(&[d.join("in/f.txt")], &d.join("out"), ctl))
            .unwrap();
        assert_eq!(*h.asked.borrow(), 1);
        assert_eq!(read(&d.join("out/f.txt")), expect_out, "{answer:?}");
        assert_eq!(
            d.join("out/f (2).txt")
                .exists()
                .then(|| read(&d.join("out/f (2).txt")))
                .as_deref(),
            expect_extra,
            "{answer:?}"
        );
        if answer == Resolution::Replace {
            assert!(
                undos.contains(&Undo::RestoreTrashed(d.join("out/f.txt"))),
                "the replaced file is recoverable"
            );
            assert_eq!(read(&h.trash.dir.join("0")), "old");
        }
    }
}

#[test]
fn cancelling_a_conflict_stops_the_whole_job_and_reports_what_finished() {
    let d = scratch("cancelconflict");
    write(&d.join("in/a.txt"), "a");
    write(&d.join("in/b.txt"), "b");
    write(&d.join("out/b.txt"), "old");
    let h = Harness::new(&d, &[Resolution::Cancel]);
    let (done, err) = h
        .run(|ctl| {
            copy_into(
                &[d.join("in/a.txt"), d.join("in/b.txt")],
                &d.join("out"),
                ctl,
            )
        })
        .unwrap_err();
    assert!(matches!(err, OpError::Cancelled));
    assert_eq!(
        done,
        vec![Undo::RemoveCreated(d.join("out/a.txt"))],
        "a.txt was already copied and can still be undone"
    );
    assert_eq!(read(&d.join("out/b.txt")), "old");
}

#[test]
fn cancelling_mid_copy_leaves_no_partial_file_and_never_touches_the_source() {
    let d = scratch("cancelcopy");
    write(&d.join("src/big.bin"), &"x".repeat(2 * 1024 * 1024));
    fs::create_dir_all(d.join("dst")).unwrap();
    let h = Harness::new(&d, &[]);
    let mut progress = |_: &Progress| h.cancel.store(true, Ordering::Relaxed);
    let mut resolve = |_: &Conflict| Resolution::Cancel;
    let mut ctl = Ctl {
        cancel: &h.cancel,
        trash: &h.trash,
        progress: &mut progress,
        resolve: &mut resolve,
    };
    let (_, err) = copy_into(&[d.join("src")], &d.join("dst"), &mut ctl).unwrap_err();
    assert!(matches!(err, OpError::Cancelled));
    assert!(!d.join("dst/src").exists(), "the half-made copy is removed");
    assert_eq!(read(&d.join("src/big.bin")).len(), 2 * 1024 * 1024);
}

#[test]
fn a_folder_cannot_go_into_itself() {
    let d = scratch("self");
    write(&d.join("a/b/c.txt"), "x");
    let h = Harness::new(&d, &[]);
    for f in [copy_into, move_into] {
        let (done, err) = h
            .run(|ctl| f(&[d.join("a")], &d.join("a/b"), ctl))
            .unwrap_err();
        assert!(matches!(err, OpError::Invalid(_)) && done.is_empty());
    }
    assert!(d.join("a/b/c.txt").exists());
}

#[test]
fn move_relocates_and_undo_moves_back() {
    let d = scratch("move");
    write(&d.join("in/a.txt"), "A");
    write(&d.join("in/dir/b.txt"), "B");
    fs::create_dir_all(d.join("out")).unwrap();
    let h = Harness::new(&d, &[]);
    let undos = h
        .run(|ctl| move_into(&[d.join("in/a.txt"), d.join("in/dir")], &d.join("out"), ctl))
        .unwrap();
    assert!(!d.join("in/a.txt").exists() && read(&d.join("out/dir/b.txt")) == "B");
    for u in undos.iter().rev() {
        undo(u, &h.trash).unwrap();
    }
    assert_eq!(read(&d.join("in/a.txt")), "A");
    assert_eq!(read(&d.join("in/dir/b.txt")), "B");
}

#[test]
fn moving_onto_itself_is_a_quiet_no_op() {
    let d = scratch("moveself");
    write(&d.join("a.txt"), "A");
    let h = Harness::new(&d, &[]);
    let undos = h.run(|ctl| move_into(&[d.join("a.txt")], &d, ctl)).unwrap();
    assert!(undos.is_empty() && d.join("a.txt").exists());
}

#[test]
fn undo_refuses_to_overwrite_something_that_appeared_since() {
    let d = scratch("undoguard");
    write(&d.join("a.txt"), "A");
    let u = rename(&d.join("a.txt"), "b.txt").unwrap();
    write(&d.join("a.txt"), "NEW");
    assert!(matches!(
        undo(&u, &FakeTrash::new(&d)),
        Err(OpError::Invalid(_))
    ));
    assert_eq!(read(&d.join("a.txt")), "NEW");
    assert_eq!(read(&d.join("b.txt")), "A");
}

#[test]
fn trash_and_restore_round_trip() {
    let d = scratch("trash");
    write(&d.join("a.txt"), "A");
    write(&d.join("b.txt"), "B");
    let t = FakeTrash::new(&d);
    let undos = trash_all(
        &[d.join("a.txt"), d.join("b.txt")],
        &t,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!d.join("a.txt").exists() && !d.join("b.txt").exists());
    for u in &undos {
        undo(u, &t).unwrap();
    }
    assert_eq!(
        (read(&d.join("a.txt")), read(&d.join("b.txt"))),
        ("A".into(), "B".into())
    );
}

#[test]
fn a_trash_failure_keeps_earlier_undo_steps() {
    let d = scratch("trashfail");
    write(&d.join("a.txt"), "A");
    let (done, err) = trash_all(
        &[d.join("a.txt"), d.join("missing.txt")],
        &FakeTrash::new(&d),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, OpError::Io { .. }));
    assert_eq!(done, vec![Undo::RestoreTrashed(d.join("a.txt"))]);
}

#[cfg(unix)]
#[test]
fn symlinks_are_copied_as_links_not_followed() {
    let d = scratch("symlink");
    write(&d.join("real/f.txt"), "F");
    fs::create_dir_all(d.join("src")).unwrap();
    std::os::unix::fs::symlink(d.join("real"), d.join("src/link")).unwrap();
    std::os::unix::fs::symlink(&d, d.join("src/loop")).unwrap();
    fs::create_dir_all(d.join("dst")).unwrap();
    let h = Harness::new(&d, &[]);
    h.run(|ctl| copy_into(&[d.join("src")], &d.join("dst"), ctl))
        .unwrap();
    assert!(
        fs::symlink_metadata(d.join("dst/src/link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        fs::symlink_metadata(d.join("dst/src/loop"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn undoing_a_replace_brings_back_the_old_file_not_the_copy() {
    let d = scratch("undoreplace");
    write(&d.join("in/f.txt"), "new");
    write(&d.join("out/f.txt"), "old");
    let h = Harness::new(&d, &[Resolution::Replace]);
    let undos = h
        .run(|ctl| copy_into(&[d.join("in/f.txt")], &d.join("out"), ctl))
        .unwrap();
    assert_eq!(read(&d.join("out/f.txt")), "new");
    undo_steps(&undos, &h.trash, &AtomicBool::new(false)).unwrap();
    assert_eq!(read(&d.join("out/f.txt")), "old");
    assert_eq!(read(&d.join("in/f.txt")), "new", "the source is untouched");
}

#[test]
fn undoing_a_replacing_move_puts_both_files_back() {
    let d = scratch("undomovereplace");
    write(&d.join("in/f.txt"), "new");
    write(&d.join("out/f.txt"), "old");
    let h = Harness::new(&d, &[Resolution::Replace]);
    let undos = h
        .run(|ctl| move_into(&[d.join("in/f.txt")], &d.join("out"), ctl))
        .unwrap();
    undo_steps(&undos, &h.trash, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        (read(&d.join("out/f.txt")), read(&d.join("in/f.txt"))),
        ("old".into(), "new".into())
    );
}

#[test]
fn merging_a_folder_asks_again_for_each_clash_inside_and_keeps_everything_else() {
    let d = scratch("merge");
    write(&d.join("in/photos/a.jpg"), "new-a");
    write(&d.join("in/photos/b.jpg"), "new-b");
    write(&d.join("in/photos/sub/c.jpg"), "new-c");
    write(&d.join("out/photos/a.jpg"), "old-a");
    write(&d.join("out/photos/keep.jpg"), "keep");
    // Folder clash -> Merge; then a.jpg clashes -> Keep both.
    let h = Harness::new(&d, &[Resolution::Merge, Resolution::KeepBoth]);
    let undos = h
        .run(|ctl| copy_into(&[d.join("in/photos")], &d.join("out"), ctl))
        .unwrap();
    assert_eq!(*h.asked.borrow(), 2);
    assert_eq!(read(&d.join("out/photos/a.jpg")), "old-a");
    assert_eq!(read(&d.join("out/photos/a (2).jpg")), "new-a");
    assert_eq!(read(&d.join("out/photos/b.jpg")), "new-b");
    assert_eq!(read(&d.join("out/photos/sub/c.jpg")), "new-c");
    assert_eq!(read(&d.join("out/photos/keep.jpg")), "keep");
    assert!(
        d.join("in/photos/a.jpg").exists(),
        "a copy leaves the source"
    );
    // Undo removes only what the merge added.
    for u in undos.iter().rev() {
        undo(u, &h.trash).unwrap();
    }
    assert_eq!(read(&d.join("out/photos/a.jpg")), "old-a");
    assert!(!d.join("out/photos/b.jpg").exists() && !d.join("out/photos/a (2).jpg").exists());
    assert_eq!(read(&d.join("out/photos/keep.jpg")), "keep");
}

#[test]
fn moving_into_a_merge_empties_the_source_folder_and_undo_brings_it_back() {
    let d = scratch("mergemove");
    write(&d.join("in/p/a.txt"), "A");
    write(&d.join("in/p/b.txt"), "B");
    write(&d.join("out/p/a.txt"), "old");
    // Merge, then replace the clashing a.txt.
    let h = Harness::new(&d, &[Resolution::Merge, Resolution::Replace]);
    let undos = h
        .run(|ctl| move_into(&[d.join("in/p")], &d.join("out"), ctl))
        .unwrap();
    assert_eq!(read(&d.join("out/p/a.txt")), "A");
    assert_eq!(read(&d.join("out/p/b.txt")), "B");
    assert!(
        !d.join("in/p").exists(),
        "the emptied source folder is gone"
    );
    for u in undos.iter().rev() {
        undo(u, &h.trash).unwrap();
    }
    assert_eq!(read(&d.join("in/p/a.txt")), "A");
    assert_eq!(read(&d.join("in/p/b.txt")), "B");
    assert_eq!(read(&d.join("out/p/a.txt")), "old");
}

#[test]
fn skipping_inside_a_merge_move_leaves_that_item_and_its_folder_behind() {
    let d = scratch("mergeskip");
    write(&d.join("in/p/a.txt"), "A");
    write(&d.join("in/p/b.txt"), "B");
    write(&d.join("out/p/a.txt"), "old");
    let h = Harness::new(&d, &[Resolution::Merge, Resolution::Skip]);
    h.run(|ctl| move_into(&[d.join("in/p")], &d.join("out"), ctl))
        .unwrap();
    assert_eq!(read(&d.join("out/p/a.txt")), "old");
    assert_eq!(read(&d.join("out/p/b.txt")), "B");
    assert_eq!(read(&d.join("in/p/a.txt")), "A", "skipped item stays put");
}

#[test]
fn merge_is_only_a_folder_answer() {
    let d = scratch("mergefile");
    write(&d.join("in/f.txt"), "new");
    write(&d.join("out/f.txt"), "old");
    let h = Harness::new(&d, &[Resolution::Merge]);
    h.run(|ctl| copy_into(&[d.join("in/f.txt")], &d.join("out"), ctl))
        .unwrap();
    assert_eq!(read(&d.join("out/f.txt")), "old", "nothing is overwritten");
}

#[test]
fn copy_and_move_progress_is_monotonic_and_never_exceeds_total() {
    let d = scratch("progress");
    let payload = vec![b'x'; 1024 * 1024 + 123];
    let src = d.join("in/big.bin");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    fs::write(&src, &payload).unwrap();
    fs::create_dir_all(d.join("copy_out")).unwrap();
    fs::create_dir_all(d.join("move_out")).unwrap();

    let total = payload.len() as u64;
    let trash = FakeTrash::new(&d);

    let run_checked = |is_move: bool, from: PathBuf, to: PathBuf| {
        let cancel = AtomicBool::new(false);
        let mut last = 0u64;
        let mut ticks = 0usize;
        let mut progress = |p: &Progress| {
            ticks += 1;
            assert!(
                p.bytes_done >= last,
                "progress went backwards: {} < {last}",
                p.bytes_done
            );
            assert!(
                p.bytes_done <= p.bytes_total,
                "progress exceeded total: {} > {}",
                p.bytes_done,
                p.bytes_total
            );
            last = p.bytes_done;
        };
        let mut resolve = |_: &Conflict| Resolution::Cancel;
        let mut ctl = Ctl {
            cancel: &cancel,
            trash: &trash,
            progress: &mut progress,
            resolve: &mut resolve,
        };
        if is_move {
            move_into(&[from], &to, &mut ctl).unwrap();
        } else {
            copy_into(&[from], &to, &mut ctl).unwrap();
        }
        assert_eq!(last, total, "final bytes_done must match payload size");
        assert!(ticks > 0, "expected at least one progress update");
    };

    run_checked(false, src.clone(), d.join("copy_out"));
    run_checked(true, d.join("copy_out/big.bin"), d.join("move_out"));
}

#[test]
fn failed_restore_during_undo_keeps_newer_file_in_place() {
    struct FailRestore;
    impl TrashBackend for FailRestore {
        fn trash(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn restore(&self, _: &Path) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::NotFound, "trash emptied"))
        }
    }
    let d = std::env::temp_dir().join(format!("trailmix-demo-ops-undo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    let p = d.join("file.txt");
    fs::write(&p, "new").unwrap();
    let steps = vec![
        Undo::RestoreTrashed(p.clone()),
        Undo::RemoveCreated(p.clone()),
    ];
    assert!(undo_steps(&steps, &FailRestore, &AtomicBool::new(false)).is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), "new");
    assert!(!d.join(".trailmix-undo").exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn self_paste_with_different_casing_never_trashes_source_and_symlink_rename_refuses_overwrite() {
    let d = std::env::temp_dir().join(format!("trailmix-demo-ops-safe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let sub = d.join("Photos");
    fs::create_dir_all(&sub).unwrap();

    // On case-insensitive Windows/macOS, pasting `Photos/a.txt` into `photos` must NOT trigger
    // a Replace conflict that trashes the source file itself.
    #[cfg(any(windows, target_os = "macos"))]
    {
        let src = sub.join("a.txt");
        fs::write(&src, "important").unwrap();
        let h = Harness::new(&d, &[Resolution::Replace]);
        let lower_dir = d.join("photos");
        h.run(|ctl| copy_into(std::slice::from_ref(&src), &lower_dir, ctl))
            .unwrap();
        assert_eq!(fs::read_to_string(&src).unwrap(), "important");
        assert!(sub.join("a (2).txt").is_file());
        assert_eq!(
            *h.asked.borrow(),
            0,
            "self-paste must not prompt a conflict"
        );
        assert!(
            h.trash.items.borrow().is_empty(),
            "source must not be trashed"
        );
    }

    // On Unix, renaming a symlink onto its own target must be refused rather than overwriting target.
    #[cfg(unix)]
    {
        let target = sub.join("target.txt");
        fs::write(&target, "keep-me").unwrap();
        let link = sub.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(
            rename(&link, "target.txt").is_err(),
            "renaming symlink onto its target must be rejected"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep-me");
    }

    let _ = fs::remove_dir_all(&d);
}

#[test]
fn large_and_pipelined_file_copies_preserve_exact_bytes_and_progress() {
    let d = scratch("large-copy");
    let src_dir = d.join("src");
    let dst_dir = d.join("dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();

    // 2.5 MiB exercises the pipelined ring-buffer copier; 5 MiB exercises Windows CopyFileExW
    // with COPY_FILE_NO_BUFFERING (and pipelined copier on non-Windows).
    let med_data: Vec<u8> = (0..2_500_000usize).map(|i| (i % 251) as u8).collect();
    let big_data: Vec<u8> = (0..5_200_000usize).map(|i| ((i * 7) % 251) as u8).collect();
    let med_src = src_dir.join("medium.bin");
    let big_src = src_dir.join("large.bin");
    fs::write(&med_src, &med_data).unwrap();
    fs::write(&big_src, &big_data).unwrap();

    let mut events = Vec::new();
    let h = Harness::new(&d, &[]);
    let mut progress = |p: &Progress| {
        events.push(p.bytes_done);
        *h.last_progress.borrow_mut() = p.clone();
    };
    let mut resolve = |_: &Conflict| Resolution::Cancel;
    let mut ctl = Ctl {
        cancel: &h.cancel,
        trash: &h.trash,
        progress: &mut progress,
        resolve: &mut resolve,
    };
    let undos = copy_into(&[med_src.clone(), big_src.clone()], &dst_dir, &mut ctl).unwrap();
    assert_eq!(undos.len(), 2);
    assert!(
        events.len() >= 4,
        "expected intermediate progress updates for both files, got {events:?}"
    );

    let med_dst = dst_dir.join("medium.bin");
    let big_dst = dst_dir.join("large.bin");
    assert_eq!(fs::read(&med_dst).unwrap(), med_data);
    assert_eq!(fs::read(&big_dst).unwrap(), big_data);

    let expected_total = (med_data.len() + big_data.len()) as u64;
    let prog = h.last_progress.borrow();
    assert_eq!(prog.bytes_total, expected_total);
    assert_eq!(prog.bytes_done, expected_total);

    let _ = fs::remove_dir_all(&d);
}
