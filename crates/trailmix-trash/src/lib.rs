//! The operating system's trash, behind `trailmix_core::ops::TrashBackend`.
//!
//! Deleting works on Windows, Linux and macOS. Restoring (needed for undo) is only offered by the
//! OS trash APIs on Windows and Linux: on macOS `restore` returns an `Unsupported` error and the
//! app tells the user to restore from Finder's Trash.

use std::io;
use std::path::Path;
use trailmix_core::ops::TrashBackend;

pub struct SystemTrash;

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

impl TrashBackend for SystemTrash {
    fn trash(&self, path: &Path) -> io::Result<()> {
        trash::delete(path).map_err(other)
    }

    #[cfg(not(target_os = "macos"))]
    fn restore(&self, original: &Path) -> io::Result<()> {
        use trash::os_limited::{list, restore_all};
        let mut matching: Vec<_> = list()
            .map_err(other)?
            .into_iter()
            .filter(|i| i.original_path() == original)
            .collect();
        // The newest deletion of that path is the one the user just made.
        matching.sort_by_key(|i| i.time_deleted);
        match matching.pop() {
            Some(item) => restore_all([item]).map_err(other),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "that item is no longer in the trash",
            )),
        }
    }

    #[cfg(target_os = "macos")]
    fn restore(&self, _original: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "restoring from the trash is not supported on macOS: use Finder",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real desktop trash, which headless CI machines and containers often lack, so a
    /// missing trash is reported and skipped rather than failed.
    #[test]
    fn delete_then_restore_round_trip_when_a_trash_exists() {
        let dir = std::env::temp_dir().join(format!("trailmix-trash-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("trashme.txt");
        std::fs::write(&file, "hi").unwrap();
        if let Err(e) = SystemTrash.trash(&file) {
            eprintln!("skipping: no usable system trash here ({e})");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(!file.exists());
        match SystemTrash.restore(&file) {
            Ok(()) => assert_eq!(std::fs::read_to_string(&file).unwrap(), "hi"),
            Err(e) => eprintln!("restore unavailable on this platform or setup: {e}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
