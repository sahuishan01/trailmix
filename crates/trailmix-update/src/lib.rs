//! Checks GitHub Releases for a newer Trailmix, downloads its installer and verifies it.
//!
//! Safety rules: only HTTPS downloads from this project's own release URLs are accepted, the
//! installer must match the SHA-256 published beside it, nothing goes through a shell, and the
//! download is size-capped. A release without a checksum is never offered.

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const REPO: &str = "sahuishan01/trailmix";
const DOWNLOAD_PREFIX: &str = "https://github.com/sahuishan01/trailmix/releases/download/";
const MAX_INSTALLER: u64 = 300 * 1024 * 1024;

/// `major.minor.patch` plus the CI build number (0 for a tagged release).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32, pub u32);

impl Version {
    /// The version this binary was built as. CI sets `TRAILMIX_BUILD` to the run number.
    pub fn current() -> Version {
        let base = parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version(0, 0, 0, 0));
        let build = option_env!("TRAILMIX_BUILD")
            .and_then(|b| b.parse().ok())
            .unwrap_or(0);
        Version(base.0, base.1, base.2, build)
    }
}

/// True when built locally without `TRAILMIX_BUILD` set (CI always sets `TRAILMIX_BUILD` to
/// either the run number or `0` for tagged releases).
pub fn is_local_build() -> bool {
    option_env!("TRAILMIX_BUILD").is_none()
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.3 == 0 {
            write!(f, "{}.{}.{}", self.0, self.1, self.2)
        } else {
            write!(f, "{}.{}.{}.{}", self.0, self.1, self.2, self.3)
        }
    }
}

/// Reads `0.0.1`, `v0.0.1`, `0.0.1.7` and tags such as `v0.0.1-build.7`.
pub fn parse(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches('v');
    let (core, build) = match s.split_once("-build.") {
        Some((c, b)) => (c, Some(b.parse().ok()?)),
        None => (s, None),
    };
    let mut it = core.split('.').map(|p| p.parse::<u32>().ok());
    let (a, b, c) = (it.next()??, it.next()??, it.next()??);
    let d = match (it.next(), build) {
        (Some(x), None) => x?,
        (None, Some(b)) => b,
        (None, None) => 0,
        _ => return None,
    };
    if it.next().is_some() {
        return None;
    }
    Some(Version(a, b, c, d))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    pub page: String,
    pub installer_name: String,
    pub installer_url: String,
    pub sha256_url: String,
}

/// The newest release newer than `current` that carries an installer and its checksum.
pub fn pick(releases: &serde_json::Value, current: Version, prereleases: bool) -> Option<Release> {
    let mut best: Option<Release> = None;
    for r in releases.as_array()? {
        if r["draft"].as_bool() == Some(true) {
            continue;
        }
        if !prereleases && r["prerelease"].as_bool() == Some(true) {
            continue;
        }
        let Some(tag) = r["tag_name"].as_str() else {
            continue;
        };
        let Some(version) = parse(tag) else { continue };
        if version <= current || best.as_ref().is_some_and(|b| b.version >= version) {
            continue;
        }
        let assets = r["assets"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let url_of = |name: &str| {
            assets
                .iter()
                .find(|a| a["name"].as_str() == Some(name))
                .and_then(|a| a["browser_download_url"].as_str())
                .filter(|u| u.starts_with(DOWNLOAD_PREFIX))
                .map(str::to_string)
        };
        let Some(inst) = assets
            .iter()
            .filter_map(|a| a["name"].as_str())
            .find(|n| n.starts_with("Trailmix-Setup-") && n.ends_with(".exe") && !n.contains('/'))
        else {
            continue;
        };
        let (Some(installer_url), Some(sha256_url)) =
            (url_of(inst), url_of(&format!("{inst}.sha256")))
        else {
            continue;
        };
        best = Some(Release {
            version,
            tag: tag.to_string(),
            page: r["html_url"].as_str().unwrap_or_default().to_string(),
            installer_name: inst.to_string(),
            installer_url,
            sha256_url,
        });
    }
    best
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(30))
        .user_agent("trailmix-updater")
        .https_only(true)
        .build()
}

/// What a check found: the release to offer (if any) and the newest version GitHub lists at
/// all, so "up to date" can show what it was compared with.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub release: Option<Release>,
    pub newest: Option<Version>,
}

/// The highest version among the (non-draft) releases listed.
pub fn newest(releases: &serde_json::Value) -> Option<Version> {
    releases
        .as_array()?
        .iter()
        .filter(|r| r["draft"].as_bool() != Some(true))
        .filter_map(|r| parse(r["tag_name"].as_str()?))
        .max()
}

/// Asks GitHub for the newest newer release. `release: None` means you are up to date.
pub fn check(current: Version, prereleases: bool) -> Result<Checked, String> {
    let a = agent();
    // When on the stable channel, query `/releases/latest` first so a stable release is never
    // hidden behind >20 newer CI prerelease builds.
    if !prereleases {
        let latest_url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        if let Ok(resp) = a
            .get(&latest_url)
            .set("Accept", "application/vnd.github+json")
            .call()
        {
            let mut body = Vec::new();
            if resp
                .into_reader()
                .take(1024 * 1024)
                .read_to_end(&mut body)
                .is_ok()
                && let Ok(one) = serde_json::from_slice::<serde_json::Value>(&body)
            {
                let arr = serde_json::Value::Array(vec![one]);
                return Ok(Checked {
                    release: pick(&arr, current, false),
                    newest: newest(&arr),
                });
            }
        }
    }
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=20");
    let resp = a
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("update check failed: {e}"))?;
    let mut body = Vec::new();
    resp.into_reader()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut body)
        .map_err(|e| format!("update check failed: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("update check failed: {e}"))?;
    Ok(Checked {
        release: pick(&json, current, prereleases),
        newest: newest(&json),
    })
}

/// First 64-hex token of a `.sha256` file (also accepts `hash  filename` lines).
pub fn parse_checksum(text: &str) -> Option<String> {
    let t = text.split_whitespace().next()?.to_ascii_lowercase();
    (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then_some(t)
}

/// Downloads the installer into `dir`, checks its SHA-256 and returns its path. A file that does
/// not match is deleted.
pub fn download(rel: &Release, dir: &Path) -> Result<PathBuf, String> {
    let ok = |u: &str| u.starts_with(DOWNLOAD_PREFIX);
    if !ok(&rel.installer_url) || !ok(&rel.sha256_url) || rel.installer_name.contains(['/', '\\']) {
        return Err("refusing a download from an unexpected address".into());
    }
    let a = agent();
    let sum = a
        .get(&rel.sha256_url)
        .call()
        .map_err(|e| format!("checksum download failed: {e}"))?
        .into_string()
        .map_err(|e| format!("checksum download failed: {e}"))?;
    let want = parse_checksum(&sum).ok_or("the published checksum is malformed")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(&rel.installer_name);
    let part = dir.join(format!("{}.part", rel.installer_name));
    let resp = a
        .get(&rel.installer_url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut src = resp.into_reader().take(MAX_INSTALLER + 1);
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let (mut hash, mut total, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
    let write_res = (|| -> Result<(), String> {
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|e| format!("download failed: {e}"))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_INSTALLER {
                return Err("the installer is larger than expected".into());
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    drop(out);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        let _ = std::fs::remove_file(&part);
        return Err("the download does not match its published checksum".into());
    }
    std::fs::rename(&part, &path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    Ok(path)
}

/// Starts the verified installer with no window at all; it closes and restarts Trailmix itself.
pub fn launch(installer: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("self-update installs on Windows only; download the release instead".into());
    }
    std::process::Command::new(installer)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/CLOSEAPPLICATIONS"])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start the installer: {e}"))
}

const MAX_PLUGIN_PACKAGE: u64 = 24 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginSource {
    Repo { owner: String, repo: String },
    DirectUrl { url: String, file_name: String },
}

fn is_valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Parses a GitHub plugin reference:
/// - `owner/repo`
/// - `https://github.com/owner/repo` (or `/releases...` page URL)
/// - `https://github.com/owner/repo/releases/download/<tag>/<file.tmplugin|.zip>`
pub fn parse_github_plugin_source(input: &str) -> Result<PluginSource, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Enter a GitHub repo (owner/repo) or release URL".into());
    }
    if raw.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\') {
        return Err("Invalid characters in plugin URL".into());
    }
    let path = if let Some(rest) = raw.strip_prefix("https://github.com/") {
        rest
    } else if raw.contains("://") {
        return Err("Only https://github.com/ links are allowed".into());
    } else {
        raw
    };
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .trim_matches('/');
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts
        .iter()
        .any(|&p| p == "." || p == ".." || p.contains(".."))
    {
        return Err("Invalid path segments in plugin URL".into());
    }
    if parts.len() < 2 {
        return Err("Expected owner/repo or https://github.com/owner/repo".into());
    }
    let (owner, repo) = (parts[0], parts[1].strip_suffix(".git").unwrap_or(parts[1]));
    if !is_valid_slug(owner) || !is_valid_slug(repo) {
        return Err("Invalid GitHub owner or repository name".into());
    }
    if parts.len() >= 6 && parts[2] == "releases" && parts[3] == "download" {
        let file = *parts.last().unwrap_or(&"");
        let lower = file.to_ascii_lowercase();
        if (lower.ends_with(".tmplugin") || lower.ends_with(".zip"))
            && !file.contains("..")
            && !file.contains('/')
            && !file.contains('\\')
        {
            return Ok(PluginSource::DirectUrl {
                url: raw.to_string(),
                file_name: file.to_string(),
            });
        }
        return Err("Release asset must be a .tmplugin or .zip file".into());
    }
    Ok(PluginSource::Repo {
        owner: owner.to_string(),
        repo: repo.to_string(),
    })
}

/// Downloads a `.tmplugin` (or `.zip`) package from GitHub Releases into `dest_dir` with HTTPS,
/// host, and size checks.
pub fn download_github_plugin(input: &str, dest_dir: &Path) -> Result<PathBuf, String> {
    let source = parse_github_plugin_source(input)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent("trailmix-updater")
        .https_only(true)
        .build();
    let (url, file_name, sha256_url) = match source {
        PluginSource::DirectUrl { url, file_name } => (url, file_name, None),
        PluginSource::Repo { owner, repo } => {
            let api = format!("https://api.github.com/repos/{owner}/{repo}/releases");
            let resp = agent
                .get(&api)
                .set("Accept", "application/vnd.github+json")
                .call()
                .map_err(|e| format!("could not query GitHub releases: {e}"))?;
            let releases: serde_json::Value =
                serde_json::from_reader(resp.into_reader().take(2 * 1024 * 1024))
                    .map_err(|e| format!("invalid GitHub releases JSON: {e}"))?;
            let prefix = format!("https://github.com/{owner}/{repo}/releases/download/");
            let mut chosen: Option<(String, String, Option<String>)> = None;
            let mut fallback_zip: Option<(String, String, Option<String>)> = None;
            if let Some(arr) = releases.as_array() {
                for r in arr {
                    if r["draft"].as_bool() == Some(true) || r["prerelease"].as_bool() == Some(true)
                    {
                        continue;
                    }
                    let assets = r["assets"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                    let find_sha = |asset_name: &str| -> Option<String> {
                        let want = format!("{asset_name}.sha256");
                        assets.iter().find_map(|a| {
                            let n = a["name"].as_str()?;
                            let dl = a["browser_download_url"].as_str()?;
                            (n == want && dl.starts_with(&prefix)).then(|| dl.to_string())
                        })
                    };
                    for a in assets {
                        let (Some(name), Some(dl)) =
                            (a["name"].as_str(), a["browser_download_url"].as_str())
                        else {
                            continue;
                        };
                        if !dl.starts_with(&prefix)
                            || name.contains(['/', '\\'])
                            || name.contains("..")
                        {
                            continue;
                        }
                        let lower = name.to_ascii_lowercase();
                        if lower.ends_with(".tmplugin") {
                            chosen = Some((dl.to_string(), name.to_string(), find_sha(name)));
                            break;
                        } else if lower.ends_with(".zip") && fallback_zip.is_none() {
                            fallback_zip = Some((dl.to_string(), name.to_string(), find_sha(name)));
                        }
                    }
                    if chosen.is_some() || fallback_zip.is_some() {
                        break;
                    }
                }
            }
            chosen.or(fallback_zip).ok_or_else(|| {
                format!("no stable .tmplugin or .zip release asset found in {owner}/{repo}")
            })?
        }
    };
    let expected_sha = if let Some(ref sum_url) = sha256_url {
        let txt = agent
            .get(sum_url)
            .call()
            .map_err(|e| format!("plugin checksum download failed: {e}"))?
            .into_string()
            .map_err(|e| format!("plugin checksum download failed: {e}"))?;
        Some(parse_checksum(&txt).ok_or("the plugin's published checksum is malformed")?)
    } else {
        None
    };
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join(&file_name);
    let part = dest_dir.join(format!("{file_name}.part"));
    let resp = agent
        .get(&url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = resp.into_reader().take(MAX_PLUGIN_PACKAGE + 1);
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 16 * 1024];
    let mut total: u64 = 0;
    let mut hash = Sha256::new();
    let dl_res = (|| -> Result<(), String> {
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_PLUGIN_PACKAGE {
                return Err("plugin download exceeds 24 MiB limit".into());
            }
            if expected_sha.is_some() {
                hash.update(&buf[..n]);
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    drop(file);
    if let Err(e) = dl_res {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if let Some(want) = expected_sha {
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != want {
            let _ = std::fs::remove_file(&part);
            return Err("the plugin download does not match its published checksum".into());
        }
    }
    std::fs::rename(&part, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rel(tag: &str, pre: bool, with_sum: bool) -> serde_json::Value {
        let name = format!("Trailmix-Setup-{}.exe", tag.trim_start_matches('v'));
        let base = format!("{DOWNLOAD_PREFIX}{tag}/");
        let mut assets =
            vec![json!({"name": name, "browser_download_url": format!("{base}{name}")})];
        if with_sum {
            assets.push(json!({"name": format!("{name}.sha256"),
                "browser_download_url": format!("{base}{name}.sha256")}));
        }
        json!({"tag_name": tag, "prerelease": pre, "draft": false, "html_url": "x", "assets": assets})
    }

    #[test]
    fn versions_parse_and_order() {
        assert_eq!(parse("v0.0.1-build.7"), Some(Version(0, 0, 1, 7)));
        assert_eq!(parse("0.0.1.7"), Some(Version(0, 0, 1, 7)));
        assert_eq!(parse("v1.2.3"), Some(Version(1, 2, 3, 0)));
        assert_eq!(parse("nightly"), None);
        assert!(parse("v0.0.2").unwrap() > parse("v0.0.1-build.9").unwrap());
        assert!(parse("v0.0.1-build.10").unwrap() > parse("v0.0.1-build.9").unwrap());
        assert_eq!(Version(0, 0, 1, 7).to_string(), "0.0.1.7");
    }

    #[test]
    fn picks_the_newest_complete_newer_release() {
        let all = json!([
            rel("v0.0.1-build.5", true, true),
            rel("v0.0.1-build.9", true, false), // no checksum: never offered
            rel("v0.0.1-build.7", true, true),
        ]);
        let got = pick(&all, Version(0, 0, 1, 2), true).unwrap();
        assert_eq!(got.version, Version(0, 0, 1, 7));
        assert!(
            pick(&all, Version(0, 0, 1, 7), true).is_none(),
            "already current"
        );
        assert!(
            pick(&all, Version(0, 0, 1, 2), false).is_none(),
            "stable channel only"
        );
    }

    #[test]
    fn rejects_foreign_download_hosts() {
        let mut r = rel("v0.0.1-build.5", true, true);
        r["assets"][0]["browser_download_url"] =
            json!("https://evil.example/Trailmix-Setup-0.0.1.5.exe");
        assert!(pick(&json!([r]), Version(0, 0, 1, 1), true).is_none());
    }

    #[test]
    fn checksum_files_parse() {
        let h = "a".repeat(64);
        assert_eq!(
            parse_checksum(&format!("{h}  Trailmix-Setup.exe\n")),
            Some(h.clone())
        );
        assert_eq!(parse_checksum("zz"), None);
    }

    #[test]
    fn github_plugin_sources_validate() {
        assert_eq!(
            parse_github_plugin_source("sahuishan01/trailmix-web-plugin").unwrap(),
            PluginSource::Repo {
                owner: "sahuishan01".into(),
                repo: "trailmix-web-plugin".into(),
            }
        );
        assert_eq!(
            parse_github_plugin_source("https://github.com/sahuishan01/trailmix-web-plugin/")
                .unwrap(),
            PluginSource::Repo {
                owner: "sahuishan01".into(),
                repo: "trailmix-web-plugin".into(),
            }
        );
        assert_eq!(
            parse_github_plugin_source(
                "https://github.com/sahuishan01/trailmix-web-plugin/releases/download/v0.1.1-build.1/web.tmplugin"
            )
            .unwrap(),
            PluginSource::DirectUrl {
                url: "https://github.com/sahuishan01/trailmix-web-plugin/releases/download/v0.1.1-build.1/web.tmplugin".into(),
                file_name: "web.tmplugin".into(),
            }
        );
        for bad in [
            "",
            "http://github.com/a/b",
            "https://evil.example/a/b",
            "../etc/passwd",
            "https://github.com/a/b/releases/download/v1/plugin.exe",
            "https://github.com/a/b/releases/download/v1/../../../other/repo/archive/main.zip",
            "https://github.com/a/b/releases/download/v1/a\\b.tmplugin",
            "https://github.com/a/b/releases/download/v1/bad name.tmplugin",
        ] {
            assert!(
                parse_github_plugin_source(bad).is_err(),
                "expected err for {bad}"
            );
        }
    }

    #[test]
    fn local_build_matches_trailmix_build_env() {
        assert_eq!(is_local_build(), option_env!("TRAILMIX_BUILD").is_none());
    }
}
