//! SHA-256 of a file, for the Properties panel: read in blocks so memory stays small, and
//! stoppable so closing the panel ends the read.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Lower-case hex SHA-256 of the file, or `None` if it could not be read or `cancel` was set.
pub fn sha256_hex(path: &Path, cancel: &AtomicBool) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let out = h.finalize();
    Some(out.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digest_and_cancel() {
        let f = std::env::temp_dir().join(format!("trailmix-demo-sum-{}", std::process::id()));
        std::fs::write(&f, "abc").unwrap();
        assert_eq!(
            sha256_hex(&f, &AtomicBool::new(false)).as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(sha256_hex(&f, &AtomicBool::new(true)), None);
        assert_eq!(
            sha256_hex(&f.with_extension("nope"), &AtomicBool::new(false)),
            None
        );
        let _ = std::fs::remove_file(&f);
    }
}
