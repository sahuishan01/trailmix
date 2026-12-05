//! The sidebar's fixed entries: the user's standard folders and the drives. Only existence is
//! checked here; nothing is read from the places themselves.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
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
                name: format!("{} drive", &p.to_string_lossy()[..2]),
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

#[cfg(test)]
mod tests {
    use super::*;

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
