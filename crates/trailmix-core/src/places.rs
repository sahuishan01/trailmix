//! The sidebar's fixed entries: the user's standard folders and the drives. Only existence is
//! checked here; nothing is read from the places themselves.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
}

/// How full a drive is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

impl Space {
    /// Used share, 0 to 1.
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (1.0 - self.free as f64 / self.total as f64).clamp(0.0, 1.0) as f32
    }
}

/// Total and available bytes of the volume holding `path`. Can be slow on network drives, so
/// call it off the UI thread.
pub fn space_of(path: &Path) -> Option<Space> {
    // Windows resolves a missing path to the current drive; a missing path has no space.
    if !path.exists() {
        return None;
    }
    let total = fs4::total_space(path).ok()?;
    let free = fs4::available_space(path).ok()?;
    (total > 0).then_some(Space {
        total,
        free: free.min(total),
    })
}

/// Home plus the usual folders under it, skipping ones that do not exist.
pub fn standard_places(home: &Path) -> Vec<Place> {
    let mut v = vec![Place {
        name: "Home".into(),
        path: home.to_path_buf(),
    }];
    for n in [
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Music",
        "Videos",
    ] {
        let p = home.join(n);
        if p.is_dir() {
            v.push(Place {
                name: n.into(),
                path: p,
            });
        }
    }
    v
}

/// Mounted drives, best effort.
pub fn drives() -> Vec<Place> {
    #[cfg(windows)]
    {
        // A: and B: are skipped: probing an empty floppy letter can stall.
        ('C'..='Z')
            .map(|l| PathBuf::from(format!("{l}:\\")))
            .filter(|p| p.exists())
            .map(|p| Place {
                name: p.to_string_lossy()[..2].to_string(),
                path: p,
            })
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        let mut v = vec![Place {
            name: "Macintosh HD".into(),
            path: "/".into(),
        }];
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && !p.is_symlink() {
                    v.push(Place {
                        name: e.file_name().to_string_lossy().into_owned(),
                        path: p,
                    });
                }
            }
        }
        v
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let mut v = vec![Place {
            name: "File system".into(),
            path: "/".into(),
        }];
        if let Ok(src) = std::fs::read_to_string("/proc/mounts") {
            v.extend(parse_mounts(&src));
        }
        v
    }
}

/// Removable and extra mounts from `/proc/mounts` text: only places users mount drives.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn parse_mounts(src: &str) -> Vec<Place> {
    src.lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|p| p.replace("\\040", " "))
        .filter(|p| {
            p.starts_with("/media/") || p.starts_with("/mnt/") || p.starts_with("/run/media/")
        })
        .map(|p| Place {
            name: Path::new(&p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.clone()),
            path: PathBuf::from(p),
        })
        .collect()
}

/// A path without Windows' extended-length prefix: `canonicalize` returns `\\?\E:\x` and
/// `\\?\UNC\server\share`, which people should never see. Other paths pass through.
pub fn plain(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\")
        && rest.len() >= 2
        && rest.as_bytes()[1] == b':'
    {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extended_length_prefix_is_hidden() {
        assert_eq!(plain(Path::new(r"\\?\E:\")), PathBuf::from(r"E:\"));
        assert_eq!(
            plain(Path::new(r"\\?\C:\Users\me")),
            PathBuf::from(r"C:\Users\me")
        );
        assert_eq!(
            plain(Path::new(r"\\?\UNC\srv\share\x")),
            PathBuf::from(r"\\srv\share\x")
        );
        assert_eq!(plain(Path::new("/home/me")), PathBuf::from("/home/me"));
        assert_eq!(
            plain(Path::new(r"\\?\Volume{1}\")),
            PathBuf::from(r"\\?\Volume{1}\")
        );
    }

    #[test]
    fn space_of_the_temp_dir_is_sane_and_a_missing_path_has_none() {
        let s = space_of(&std::env::temp_dir()).expect("temp dir has a volume");
        assert!(s.total > 0 && s.free <= s.total);
        assert!((0.0..=1.0).contains(&s.used_fraction()));
        assert!(space_of(Path::new("/definitely/not/here")).is_none());
        assert_eq!(
            Space {
                total: 100,
                free: 25
            }
            .used_fraction(),
            0.75
        );
    }

    #[test]
    fn standard_places_skip_missing_folders() {
        let d = std::env::temp_dir().join(format!("tm-places-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Documents")).unwrap();
        let v = standard_places(&d);
        let names: Vec<_> = v.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Home", "Documents"]);
    }

    #[test]
    fn mounts_keep_only_user_mount_points_and_decode_spaces() {
        let src = "proc /proc proc rw 0 0\n/dev/sdb1 /media/me/My\\040Disk ext4 rw 0 0\n/dev/sdc /mnt/data ext4 rw 0 0\ntmpfs /run/user/1000 tmpfs rw 0 0\n";
        let v = parse_mounts(src);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "My Disk");
        assert_eq!(v[1].path, PathBuf::from("/mnt/data"));
    }
}
