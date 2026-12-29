use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use trailmix_archive::*;
use trailmix_core::ops::{OpError, Progress};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("trailmix-zip-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}
fn write(p: &Path, s: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}
fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

/// Builds a zip by hand so tests can include entries a well-behaved tool would never write.
fn hostile_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
    let mut zw = ZipWriter::new(fs::File::create(path).unwrap());
    for (name, data, mode) in entries {
        let mut o = SimpleFileOptions::default();
        if let Some(m) = mode {
            o = o.unix_permissions(*m);
        }
        zw.start_file(*name, o).unwrap();
        zw.write_all(data).unwrap();
    }
    zw.finish().unwrap();
}

#[test]
fn names() {
    assert_eq!(default_zip_name(&["/a/Photos".into()]), "Photos.zip");
    assert_eq!(
        default_zip_name(&["/a/x".into(), "/a/y".into()]),
        "Archive.zip"
    );
    let d = scratch("names");
    write(&d.join("Photos/x"), "");
    assert_eq!(
        extraction_dir(Path::new("/z/Photos.zip"), &d),
        d.join("Photos (2)")
    );
    assert!(
        is_zip(Path::new("a.ZIP")) && !is_zip(Path::new("a.zipx")) && !is_zip(Path::new("zip"))
    );
}

#[test]
fn a_folder_round_trips_with_structure_empty_dirs_and_progress() {
    let d = scratch("roundtrip");
    write(&d.join("Photos/a.txt"), "hello");
    write(&d.join("Photos/deep/b.txt"), "world!");
    fs::create_dir_all(d.join("Photos/empty")).unwrap();
    write(&d.join("note.txt"), "n");
    let zip = d.join("out.zip");
    let mut last = Progress::default();
    let skipped = compress(
        &[d.join("Photos"), d.join("note.txt")],
        &zip,
        &no_cancel(),
        &mut |p| last = p.clone(),
    )
    .unwrap();
    assert_eq!(skipped, 0);
    assert_eq!((last.bytes_done, last.bytes_total), (12, 12));
    assert!(
        !d.join(".out.zip.partial").exists(),
        "the temporary file is gone"
    );

    let dest = d.join("extracted");
    let report = extract(&zip, &dest, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(
        (report.files, report.skipped_links, report.skipped_unsafe),
        (3, 0, 0)
    );
    assert_eq!(
        fs::read_to_string(dest.join("Photos/a.txt")).unwrap(),
        "hello"
    );
    assert_eq!(
        fs::read_to_string(dest.join("Photos/deep/b.txt")).unwrap(),
        "world!"
    );
    assert!(dest.join("Photos/empty").is_dir());
    assert_eq!(fs::read_to_string(dest.join("note.txt")).unwrap(), "n");
}

#[test]
fn modification_times_survive_to_within_the_two_second_zip_resolution() {
    let d = scratch("mtime");
    write(&d.join("f.txt"), "x");
    let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options()
        .write(true)
        .open(d.join("f.txt"))
        .unwrap()
        .set_modified(when)
        .unwrap();
    compress(
        &[d.join("f.txt")],
        &d.join("t.zip"),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    extract(&d.join("t.zip"), &d.join("out"), &no_cancel(), &mut |_| {}).unwrap();
    let got = fs::metadata(d.join("out/f.txt"))
        .unwrap()
        .modified()
        .unwrap();
    let diff = got.duration_since(when).unwrap_or_else(|e| e.duration());
    assert!(diff.as_secs() <= 2, "off by {diff:?}");
}

#[cfg(unix)]
#[test]
fn permissions_survive_but_setuid_does_not() {
    use std::os::unix::fs::PermissionsExt;
    let d = scratch("perm");
    write(&d.join("run.sh"), "#!/bin/sh\n");
    fs::set_permissions(d.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    compress(
        &[d.join("run.sh")],
        &d.join("p.zip"),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    extract(&d.join("p.zip"), &d.join("out"), &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(
        fs::metadata(d.join("out/run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );

    hostile_zip(&d.join("suid.zip"), &[("tool", b"x", Some(0o4755))]);
    extract(
        &d.join("suid.zip"),
        &d.join("out2"),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        fs::metadata(d.join("out2/tool"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755,
        "setuid is dropped"
    );
}

#[test]
fn zip_slip_entries_never_leave_the_destination() {
    let d = scratch("slip");
    hostile_zip(
        &d.join("evil.zip"),
        &[
            ("../escaped.txt", b"bad", None),
            ("a/../../escaped2.txt", b"bad", None),
            ("/abs/escaped3.txt", b"bad", None),
            ("ok.txt", b"fine", None),
        ],
    );
    let dest = d.join("dest");
    let report = extract(&d.join("evil.zip"), &dest, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!((report.files, report.skipped_unsafe), (1, 3));
    assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "fine");
    assert!(!d.join("escaped.txt").exists() && !d.join("escaped2.txt").exists());
    assert!(!Path::new("/abs/escaped3.txt").exists());
    let all: Vec<_> = fs::read_dir(&d)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        all.iter()
            .all(|n| matches!(n.as_str(), "evil.zip" | "dest")),
        "nothing else appeared next to the archive: {all:?}"
    );
}

#[cfg(unix)]
#[test]
fn symlink_entries_are_skipped_not_created() {
    let d = scratch("symlink");
    let mut zw = ZipWriter::new(fs::File::create(d.join("l.zip")).unwrap());
    zw.add_symlink("link", "/etc/passwd", SimpleFileOptions::default())
        .unwrap();
    zw.start_file("real.txt", SimpleFileOptions::default())
        .unwrap();
    zw.write_all(b"r").unwrap();
    zw.finish().unwrap();
    let report = extract(&d.join("l.zip"), &d.join("out"), &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!((report.files, report.skipped_links), (1, 1));
    assert!(!d.join("out/link").exists() && fs::symlink_metadata(d.join("out/link")).is_err());
}

#[cfg(unix)]
#[test]
fn symlinks_are_skipped_when_compressing_and_counted() {
    let d = scratch("clink");
    write(&d.join("dir/f.txt"), "f");
    std::os::unix::fs::symlink(&d, d.join("dir/loop")).unwrap();
    let skipped = compress(
        &[d.join("dir")],
        &d.join("d.zip"),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(skipped, 1);
    let r = extract(&d.join("d.zip"), &d.join("out"), &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(r.files, 1);
}

#[test]
fn cancelling_leaves_nothing_behind_in_either_direction() {
    let d = scratch("cancel");
    write(&d.join("src/big.bin"), &"x".repeat(3 * 1024 * 1024));
    let cancel = AtomicBool::new(false);
    let r = compress(&[d.join("src")], &d.join("c.zip"), &cancel, &mut |_| {
        cancel.store(true, Ordering::Relaxed)
    });
    assert!(matches!(r, Err(OpError::Cancelled)));
    assert!(!d.join("c.zip").exists() && !d.join(".c.zip.partial").exists());

    compress(
        &[d.join("src")],
        &d.join("good.zip"),
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    let r = extract(&d.join("good.zip"), &d.join("out"), &cancel, &mut |_| {
        cancel.store(true, Ordering::Relaxed)
    });
    assert!(matches!(r, Err(OpError::Cancelled)));
    assert!(
        !d.join("out").exists(),
        "a cancelled extraction removes its folder"
    );
    assert!(
        d.join("src/big.bin").exists() && d.join("good.zip").exists(),
        "originals untouched"
    );
}

#[test]
fn refuses_to_overwrite_and_reports_bad_archives() {
    let d = scratch("refuse");
    write(&d.join("a.txt"), "a");
    write(&d.join("exists.zip"), "not a zip");
    assert!(matches!(
        compress(
            &[d.join("a.txt")],
            &d.join("exists.zip"),
            &no_cancel(),
            &mut |_| {}
        ),
        Err(OpError::Invalid(_))
    ));
    assert_eq!(
        fs::read_to_string(d.join("exists.zip")).unwrap(),
        "not a zip"
    );
    assert!(
        extract(
            &d.join("exists.zip"),
            &d.join("out"),
            &no_cancel(),
            &mut |_| {}
        )
        .is_err()
    );
    assert!(!d.join("out").exists(), "a bad archive leaves no folder");
    fs::create_dir(d.join("taken")).unwrap();
    assert!(matches!(
        extract(
            &d.join("exists.zip"),
            &d.join("taken"),
            &no_cancel(),
            &mut |_| {}
        ),
        Err(OpError::Invalid(_))
    ));
}

#[test]
fn archiving_a_missing_file_fails_cleanly() {
    let d = scratch("missing");
    let r = compress(
        &[d.join("nope.txt")],
        &d.join("m.zip"),
        &no_cancel(),
        &mut |_| {},
    );
    assert!(r.is_err());
    assert!(!d.join("m.zip").exists() && !d.join(".m.zip.partial").exists());
}

#[test]
fn parallel_extraction_preserves_many_files_and_monotonic_progress() {
    let d = scratch("parallel");
    let src = d.join("src");
    let mut expected = Vec::new();
    for i in 0..24usize {
        let rel = format!("dir_{}/file_{i:02}.bin", i % 4);
        let len = (i + 1) * 4096;
        let data = vec![(i as u8).wrapping_mul(37).wrapping_add(11); len];
        let p = src.join(&rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, &data).unwrap();
        expected.push((rel, data));
    }

    let zip_path = d.join("many.zip");
    compress(
        std::slice::from_ref(&src),
        &zip_path,
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap();

    let out = d.join("out");
    let mut last = 0u64;
    let mut total = 0u64;
    let mut ticks = 0usize;
    let report = extract(&zip_path, &out, &no_cancel(), &mut |p| {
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
        total = p.bytes_total;
    })
    .unwrap();

    assert_eq!(report.files, 24);
    assert!(ticks >= 2, "expected initial and final progress updates");
    assert_eq!(last, total);
    for (rel, data) in expected {
        let got = fs::read(out.join("src").join(&rel)).unwrap();
        assert_eq!(got, data, "mismatch for {rel}");
    }
}

#[test]
fn bounded_extraction_blocks_bombs_entry_limits_and_unnormalized_dots() {
    let d = scratch("bounded");
    let big = d.join("big.zip");
    // 1 MiB of zeros compresses to ~1 KiB; must be rejected when max_bytes is 64 KiB.
    let payload = vec![0u8; 1024 * 1024];
    hostile_zip(&big, &[("huge.bin", &payload, None)]);
    let err = extract_zip_bounded(
        &big,
        &d.join("out-big"),
        64 * 1024,
        10,
        &no_cancel(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, OpError::Invalid(_)), "{err:?}");
    assert!(!d.join("out-big").exists());

    // Entry with `a/../b.txt` must be skipped as unsafe instead of failing extraction.
    let tricky = d.join("tricky.zip");
    hostile_zip(
        &tricky,
        &[("a/../b.txt", b"sneaky", None), ("ok.txt", b"good", None)],
    );
    let rep = extract(&tricky, &d.join("out-tricky"), &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(rep.skipped_unsafe, 1);
    assert_eq!(rep.files, 1);
    assert_eq!(
        fs::read_to_string(d.join("out-tricky/ok.txt")).unwrap(),
        "good"
    );

    // Duplicate/case-colliding entries must not abort extraction.
    let dup = d.join("dup.zip");
    hostile_zip(
        &dup,
        &[("Readme.md", b"one", None), ("readme.md", b"two", None)],
    );
    let rep = extract(&dup, &d.join("out-dup"), &no_cancel(), &mut |_| {}).unwrap();
    assert!(rep.files >= 1);
}
