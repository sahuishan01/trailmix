//! Network locations typed in the address bar: `smb://host/share/dir`, `sftp://user@host/dir`,
//! `\\host\share\dir`. Nothing here touches the network; it decides what the app should do on
//! each system, so the rules are testable.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Mac,
    /// Linux and other Unix: mounts come from GVfs (`gio mount`).
    Other,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Other
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// A normal path (a mapped drive, a UNC path, a mount): just go there.
    Go(PathBuf),
    /// Mount `url` with `gio`, then go to `path` (GVfs's folder for it).
    Mount { url: String, path: PathBuf },
    /// Ask the system to mount `url` (macOS Finder); it then appears under /Volumes.
    HandOff(String),
    /// Cannot be done here; say why.
    Unsupported(String),
}

fn clean(seg: &str) -> bool {
    !seg.is_empty() && seg != "." && seg != ".." && !seg.contains(['\\', '\0'])
}

/// What to do with what was typed. `runtime_dir` is `$XDG_RUNTIME_DIR` (where GVfs mounts).
pub fn plan(typed: &str, platform: Platform, runtime_dir: Option<&str>) -> Plan {
    let t = typed.trim();
    let lower = t.to_ascii_lowercase();
    if let Some(rest) = t.strip_prefix("\\\\").or_else(|| t.strip_prefix("//")) {
        // `\\host\share` is already a path on Windows; elsewhere it is the same as smb://.
        let parts: Vec<&str> = rest.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
        if parts.len() >= 2 && platform != Platform::Windows {
            return plan(&format!("smb://{}", parts.join("/")), platform, runtime_dir);
        }
        return Plan::Go(PathBuf::from(t.replace('/', "\\")));
    }
    let (scheme, rest) = match lower.split_once("://") {
        Some((s, _)) if matches!(s, "smb" | "sftp" | "ssh") => (s.to_string(), &t[s.len() + 3..]),
        _ => return Plan::Go(PathBuf::from(t)),
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let (user, host) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let bad_user = user.is_some_and(|u| {
        u.is_empty()
            || !u
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
    });
    if host.is_empty()
        || host == "."
        || host == ".."
        || host.starts_with('.')
        || host.ends_with('.')
        || bad_user
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:[]".contains(c))
        || !segs
            .iter()
            .all(|s| clean(s) && !s.chars().any(|c| c.is_control()))
    {
        return Plan::Unsupported(format!("“{t}” is not a valid server address"));
    }
    let url = format!("{scheme}://{rest}");
    match (scheme.as_str(), platform) {
        ("smb", Platform::Windows) => {
            if segs.is_empty() {
                return Plan::Unsupported("Name the share too: smb://server/share".into());
            }
            Plan::Go(PathBuf::from(format!("\\\\{host}\\{}", segs.join("\\"))))
        }
        ("smb", Platform::Mac) => Plan::HandOff(url),
        ("smb", Platform::Other) => {
            let Some(share) = segs.first() else {
                return Plan::Unsupported("Name the share too: smb://server/share".into());
            };
            let mut path = PathBuf::from(runtime_dir.unwrap_or("/run/user/1000"))
                .join("gvfs")
                .join(format!("smb-share:server={host},share={share}"));
            path.extend(&segs[1..]);
            Plan::Mount {
                url: format!("smb://{host}/{share}"),
                path,
            }
        }
        (_, Platform::Other) => {
            let user = authority.rsplit_once('@').map(|(u, _)| u);
            if let Some(u) = user
                && (u.is_empty()
                    || !u
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)))
            {
                return Plan::Unsupported(format!("“{t}” is not a valid server address"));
            }
            let (host_only, port) = if let Some(rest) = host.strip_prefix('[') {
                if let Some((addr, after)) = rest.split_once("]:") {
                    (format!("[{addr}]"), Some(after))
                } else {
                    (host.to_string(), None)
                }
            } else if let Some((h, p)) = host.split_once(':') {
                (h.to_string(), Some(p))
            } else {
                (host.to_string(), None)
            };
            let mut name = format!("sftp:host={host_only}");
            if let Some(p) = port
                && !p.is_empty()
            {
                name.push_str(&format!(",port={p}"));
            }
            if let Some(u) = user {
                name.push_str(&format!(",user={u}"));
            }
            let mut path = PathBuf::from(runtime_dir.unwrap_or("/run/user/1000"))
                .join("gvfs")
                .join(name);
            path.extend(&segs);
            Plan::Mount {
                url: format!("sftp://{authority}"),
                path,
            }
        }
        (_, Platform::Windows) => {
            // Windows has no SFTP of its own. SSHFS-Win (on WinFsp) exposes servers as
            // `\\sshfs.r\user@host[!port]\path`, which then behaves like any network folder.
            let Some((user, hostport)) = authority.rsplit_once('@') else {
                return Plan::Unsupported("Name the user too: sftp://user@server/folder".into());
            };
            let hostport = if let Some(rest) = hostport.strip_prefix('[') {
                if let Some((addr, after)) = rest.split_once("]:") {
                    format!("[{addr}]!{after}")
                } else {
                    hostport.to_string()
                }
            } else {
                hostport.replacen(':', "!", 1)
            };
            if user.is_empty()
                || !user
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
            {
                return Plan::Unsupported(format!("“{t}” is not a valid server address"));
            }
            Plan::Go(PathBuf::from(format!(
                "\\\\sshfs.r\\{user}@{hostport}\\{}",
                segs.join("\\")
            )))
        }
        _ => Plan::Unsupported("Servers cannot be opened on this system".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smb_becomes_a_unc_path_on_windows() {
        assert_eq!(
            plan("smb://nas/photos/2024", Platform::Windows, None),
            Plan::Go(PathBuf::from(r"\\nas\photos\2024"))
        );
        assert_eq!(
            plan(r"\\nas\photos", Platform::Windows, None),
            Plan::Go(PathBuf::from(r"\\nas\photos"))
        );
        assert!(matches!(
            plan("smb://nas", Platform::Windows, None),
            Plan::Unsupported(_)
        ));
    }

    #[test]
    fn linux_mounts_through_gvfs_and_mac_hands_off() {
        assert_eq!(
            plan(
                "smb://nas/photos/2024",
                Platform::Other,
                Some("/run/user/7")
            ),
            Plan::Mount {
                url: "smb://nas/photos".into(),
                path: PathBuf::from("/run/user/7/gvfs/smb-share:server=nas,share=photos/2024"),
            }
        );
        assert_eq!(
            plan(r"\\nas\photos", Platform::Other, Some("/run/user/7")),
            plan("smb://nas/photos", Platform::Other, Some("/run/user/7"))
        );
        assert_eq!(
            plan("smb://nas/x", Platform::Mac, None),
            Plan::HandOff("smb://nas/x".into())
        );
        assert!(matches!(
            plan("sftp://me@box/home/me", Platform::Other, Some("/r")),
            Plan::Mount { path, .. } if path.as_path() == std::path::Path::new("/r/gvfs/sftp:host=box,user=me/home/me")
        ));
        // Windows: SFTP goes through SSHFS-Win, which needs a user name.
        assert!(matches!(
            plan("sftp://box/", Platform::Windows, None),
            Plan::Unsupported(_)
        ));
        assert_eq!(
            plan("sftp://me@box:2222/home/me", Platform::Windows, None),
            Plan::Go(PathBuf::from(r"\\sshfs.r\me@box!2222\home\me"))
        );
        assert_eq!(
            plan("sftp://me@box", Platform::Windows, None),
            Plan::Go(PathBuf::from(r"\\sshfs.r\me@box\"))
        );
        assert_eq!(
            plan("sftp://alice@[::1]:2222/share", Platform::Windows, None),
            Plan::Go(PathBuf::from(r"\\sshfs.r\alice@[::1]!2222\share"))
        );
        assert_eq!(
            plan(
                "sftp://me@box:2222/home/me",
                Platform::Other,
                Some("/run/user/1000")
            ),
            Plan::Mount {
                url: "sftp://me@box:2222".into(),
                path: PathBuf::from("/run/user/1000/gvfs/sftp:host=box,port=2222,user=me/home/me"),
            }
        );
        assert!(matches!(
            plan("sftp://bad,user@box/share", Platform::Other, None),
            Plan::Unsupported(_)
        ));
    }

    #[test]
    fn plain_paths_pass_through_and_bad_servers_are_refused() {
        assert_eq!(
            plan("/tmp/x", Platform::Other, None),
            Plan::Go(PathBuf::from("/tmp/x"))
        );
        assert_eq!(
            plan(r"E:\data", Platform::Windows, None),
            Plan::Go(PathBuf::from(r"E:\data"))
        );
        assert!(matches!(
            plan("smb://na s/x", Platform::Other, None),
            Plan::Unsupported(_)
        ));
        assert!(matches!(
            plan("smb://nas/../x", Platform::Other, None),
            Plan::Unsupported(_)
        ));
    }
}
