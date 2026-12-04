//! Real filesystem events. Timeouts are generous because CI machines are slow.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use trailmix_watch::DirWatcher;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("trailmix-watch-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    // Canonical, because some platforms report events under the resolved path.
    fs::canonicalize(&d).unwrap()
}

fn watcher() -> (DirWatcher, Receiver<PathBuf>) {
    let (tx, rx) = channel();
    (DirWatcher::new(move |p| drop(tx.send(p))).unwrap(), rx)
}

fn set(dirs: &[&PathBuf]) -> HashSet<PathBuf> {
    dirs.iter().map(|d| (*d).clone()).collect()
}

fn count_for(rx: &Receiver<PathBuf>, wait: Duration) -> usize {
    let mut n = 0;
    while rx.recv_timeout(wait).is_ok() {
        n += 1;
    }
    n
}

/// macOS delivers events for changes made just before a watch started; wait them out.
fn settle(rx: &Receiver<PathBuf>) {
    std::thread::sleep(Duration::from_millis(500));
    while rx.recv_timeout(Duration::from_millis(500)).is_ok() {}
}

#[test]
fn creating_a_file_reports_the_folder() {
    let d = scratch("create");
    let (mut w, rx) = watcher();
    assert!(w.set_dirs(&set(&[&d])).is_empty());
    fs::write(d.join("new.txt"), "x").unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)).expect("an event"),
        d
    );
}

#[test]
fn deleting_and_renaming_report_the_folder() {
    let d = scratch("delrename");
    fs::write(d.join("a.txt"), "x").unwrap();
    fs::write(d.join("b.txt"), "x").unwrap();
    let (mut w, rx) = watcher();
    w.set_dirs(&set(&[&d]));
    fs::remove_file(d.join("a.txt")).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)).expect("delete"), d);
    count_for(&rx, Duration::from_millis(500));
    fs::rename(d.join("b.txt"), d.join("c.txt")).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)).expect("rename"), d);
}

#[test]
fn a_burst_of_writes_is_a_handful_of_reports_not_hundreds() {
    let d = scratch("burst");
    let (mut w, rx) = watcher();
    w.set_dirs(&set(&[&d]));
    for i in 0..300 {
        fs::write(d.join(format!("f{i}")), "x").unwrap();
    }
    rx.recv_timeout(Duration::from_secs(10)).expect("an event");
    let n = 1 + count_for(&rx, Duration::from_millis(800));
    assert!(n <= 5, "300 writes produced {n} reports");
}

#[test]
fn reading_the_folder_does_not_trigger_a_report() {
    let d = scratch("noloop");
    fs::write(d.join("a.txt"), "x").unwrap();
    let (mut w, rx) = watcher();
    w.set_dirs(&set(&[&d]));
    settle(&rx);
    for _ in 0..20 {
        let _ = fs::read_dir(&d).unwrap().count();
        let _ = fs::read_to_string(d.join("a.txt"));
    }
    assert_eq!(
        count_for(&rx, Duration::from_millis(700)),
        0,
        "listing a folder must not cause another listing"
    );
}

#[test]
fn unwatched_folders_and_other_folders_are_silent() {
    let (a, b) = (scratch("silent-a"), scratch("silent-b"));
    let (mut w, rx) = watcher();
    w.set_dirs(&set(&[&a]));
    settle(&rx);
    fs::write(b.join("x"), "x").unwrap();
    assert_eq!(count_for(&rx, Duration::from_millis(600)), 0);
    w.set_dirs(&set(&[&b]));
    settle(&rx);
    fs::write(a.join("y"), "y").unwrap();
    assert_eq!(
        count_for(&rx, Duration::from_millis(600)),
        0,
        "a is no longer watched"
    );
    fs::write(b.join("z"), "z").unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10))
            .expect("b is watched now"),
        b
    );
}

#[test]
fn watching_a_missing_folder_fails_softly() {
    let (mut w, _rx) = watcher();
    let missing = PathBuf::from("/definitely/not/here");
    let failed = w.set_dirs(&set(&[&missing]));
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, missing);
}

// Windows' directory watch API does not report removal of the watched folder itself,
// so there the folder only shows its error on the next refresh.
#[cfg(not(windows))]
#[test]
fn deleting_the_watched_folder_itself_is_reported() {
    let parent = scratch("rmself");
    let d = parent.join("inner");
    fs::create_dir(&d).unwrap();
    let (mut w, rx) = watcher();
    w.set_dirs(&set(&[&d]));
    fs::remove_dir(&d).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10))
            .expect("the folder vanished"),
        d
    );
}
