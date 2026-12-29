//! Installing and sharing plugins. A plugin travels as a zip (`.tmplugin` or `.zip`) holding its
//! `plugin.toml` and wasm. Installing never runs any of it: the package is unpacked into a
//! staging folder (the archive reader refuses paths that climb out), its manifest is read, and
//! the user is shown what it asks for before anything is moved into the plugins folder.

use crate::app::{App, Msg};
use crate::overlays::{scrim, small_chip};
use crate::view::c;
use rune::tok::type_;
use rune::{col, el, row, spacer, text};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use trailmix_plugin::Manifest;

/// Larger packages are refused: plugins are tiny.
const MAX_PACKAGE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_STAGED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_STAGED_ENTRIES: usize = 256;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_WASM_BYTES: u64 = 16 * 1024 * 1024;

static STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn is_plugin_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tmplugin") || e.eq_ignore_ascii_case("zip"))
}

/// A package that was unpacked and passed the checks, waiting for the user's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Staged {
    pub root: PathBuf,
    pub id: String,
    pub name: String,
    pub version: String,
    pub permissions: Vec<&'static str>,
    pub commands: usize,
    pub columns: usize,
    /// A plugin with this id is installed and would be replaced.
    pub replaces: Option<String>,
    /// GitHub repo/URL this package was downloaded from, if any.
    pub source: Option<String>,
}

/// Unpacks `package` into `staging` and checks it. Nothing of it is executed.
pub fn stage(package: &Path, staging: &Path, existing: &Path) -> Result<Staged, String> {
    if !is_plugin_archive(package) {
        return Err("plugin packages must be .tmplugin or .zip files".into());
    }
    let meta = std::fs::metadata(package).map_err(|e| format!("cannot read the file: {e}"))?;
    if meta.len() > MAX_PACKAGE_BYTES {
        return Err("that file is too large to be a plugin".into());
    }
    let _ = std::fs::remove_dir_all(staging);
    if let Some(parent) = staging.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let fail = |e: String| {
        let _ = std::fs::remove_dir_all(staging);
        e
    };
    trailmix_archive::extract_zip_bounded(
        package,
        staging,
        MAX_STAGED_BYTES,
        MAX_STAGED_ENTRIES,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .map_err(|e| fail(format!("not a plugin package: {e}")))?;
    let root = find_root(staging).ok_or_else(|| fail("no plugin.toml inside".to_string()))?;
    let manifest_file = root.join("plugin.toml");
    let len = std::fs::metadata(&manifest_file)
        .map_err(|e| fail(e.to_string()))?
        .len();
    if len > MAX_MANIFEST_BYTES {
        return Err(fail("plugin.toml is too large".into()));
    }
    let src = std::fs::read_to_string(&manifest_file).map_err(|e| fail(e.to_string()))?;
    let m = Manifest::parse(&src).map_err(fail)?;
    let entry = root.join(&m.entry);
    let ok = std::fs::canonicalize(&entry)
        .ok()
        .zip(std::fs::canonicalize(&root).ok())
        .is_some_and(|(e, r)| e.starts_with(r) && e.is_file())
        && std::fs::metadata(&entry).is_ok_and(|m| m.len() <= MAX_WASM_BYTES);
    if !ok {
        return Err(fail(format!(
            "the plugin's module `{}` is missing or too large",
            m.entry.display()
        )));
    }
    let replaces = existing
        .join(&m.id)
        .join("plugin.toml")
        .is_file()
        .then(|| m.id.clone());
    Ok(Staged {
        root,
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        permissions: m.permissions.iter().map(|p| p.name()).collect(),
        commands: m.commands.len(),
        columns: m.columns.len(),
        replaces,
        source: None,
    })
}

/// The folder holding `plugin.toml`: the staging folder itself or its only subfolder.
fn find_root(staging: &Path) -> Option<PathBuf> {
    if staging.join("plugin.toml").is_file() {
        return Some(staging.to_path_buf());
    }
    let mut dirs = std::fs::read_dir(staging)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir());
    let one = dirs.next()?;
    (dirs.next().is_none() && one.join("plugin.toml").is_file()).then_some(one)
}

/// Moves a staged plugin into `plugins`, replacing an older copy.
pub fn install(staged: &Staged, plugins: &Path) -> Result<(), String> {
    std::fs::create_dir_all(plugins).map_err(|e| e.to_string())?;
    let dest = plugins.join(&staged.id);
    let old = plugins.join(format!(".{}.old", staged.id));
    let _ = std::fs::remove_dir_all(&old);
    if dest.exists() {
        std::fs::rename(&dest, &old).map_err(|e| format!("cannot replace the old copy: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&staged.root, &dest) {
        // Put the old copy back so a failure never loses a working plugin.
        if old.exists() {
            let _ = std::fs::rename(&old, &dest);
        }
        return Err(format!("cannot install: {e}"));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// What a permission lets a plugin do, in plain words.
pub fn describe(permission: &str) -> &'static str {
    match permission {
        "notify" => "show messages in the status bar",
        "clipboard" => "put text on your clipboard",
        "navigate" => "open folders",
        "selection" => "see the paths of the files you select",
        "cwd" => "see the path of the folder you have open",
        "columns" => "see the paths of the files in the list, to fill columns",
        "webview" => "open a sandboxed native browser pane",
        "fs_stats" => "read file and folder sizes (no file contents)",
        "ui" => "render a custom UI modal inside Trailmix",
        _ => "something unknown",
    }
}

impl App {
    fn staging_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .map(|p| p.join("cache").join("plugin-staging"))
            .unwrap_or_else(|| std::env::temp_dir().join("trailmix-plugin-staging"))
    }

    fn next_staging_dir(&self) -> PathBuf {
        let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.staging_dir().join(format!("s-{seq}"))
    }

    fn cleanup_staged_dir(&self, staged: &Staged) {
        let base = self.staging_dir();
        if let Some(parent) = staged.root.parent()
            && parent.starts_with(&base)
            && parent != base
        {
            let _ = std::fs::remove_dir_all(parent);
        } else {
            let _ = std::fs::remove_dir_all(&staged.root);
        }
    }

    /// Reads the URL from Settings → Plugins and starts downloading/staging it from GitHub.
    pub fn install_plugin_from_settings_url(&mut self) {
        let url = self
            .overlays
            .settings
            .as_ref()
            .map(|u| u.plugin_url.text.trim().to_string())
            .unwrap_or_default();
        self.begin_github_plugin_install(url);
    }

    /// Downloads a `.tmplugin` / `.zip` from a GitHub repo or release asset URL and stages it
    /// for permission review before anything is installed.
    pub fn begin_github_plugin_install(&mut self, input: String) {
        if let Err(e) = trailmix_update::parse_github_plugin_source(&input) {
            self.notice = Some(e);
            return;
        }
        let dl_dir = self
            .config_path
            .parent()
            .map(|p| p.join("cache").join("plugin-download"))
            .unwrap_or_else(|| std::env::temp_dir().join("trailmix-plugin-download"));
        let (staging, plugins) = (self.next_staging_dir(), self.plugins_dir());
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        self.info = Some("Downloading plugin from GitHub…".into());
        let spawned = rune::task::spawn("trailmix-plugin-gh", move || {
            let result = trailmix_update::download_github_plugin(&input, &dl_dir).and_then(|pkg| {
                let staged_res = stage(&pkg, &staging, &plugins);
                let _ = std::fs::remove_file(&pkg);
                let mut staged = staged_res?;
                staged.source = Some(input.clone());
                Ok(staged)
            });
            let _ = tx.send(Msg::PluginStaged(result));
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.notice = Some("Could not start the GitHub download".into());
        }
    }

    /// Uninstalls a plugin from disk and reloads the plugin list.
    pub fn uninstall_plugin(&mut self, id: &str) {
        if id.is_empty() || id.contains("..") || id.contains('/') || id.contains('\\') {
            return;
        }
        if id == "web" {
            while !self.web_tabs.is_empty() {
                self.close_web_tab(0);
            }
        }
        let target = self.plugins_dir().join(id);
        match std::fs::remove_dir_all(&target) {
            Ok(()) => {
                self.settings.plugin_sources.remove(id);
                self.save_settings();
                let dir = self.plugins_dir();
                self.start_plugins(&dir);
                self.info = Some(format!("Uninstalled {id}"));
            }
            Err(e) => self.notice = Some(format!("Could not remove {id}: {e}")),
        }
    }

    /// Checks for updates for all GitHub-installed plugins sequentially, staging each newer
    /// release for user review.
    pub fn check_plugin_updates(&mut self) {
        let installed: std::collections::HashSet<String> = self
            .plugins
            .as_ref()
            .map(|h| h.info().into_iter().map(|p| p.id).collect())
            .unwrap_or_default();
        let mut list: Vec<(String, String)> = self
            .settings
            .plugin_sources
            .iter()
            .filter(|(id, _)| installed.contains(*id))
            .map(|(id, src)| (id.clone(), src.clone()))
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        self.pending_plugin_updates = list.into();
        if !self.advance_plugin_update_check() {
            self.notice = Some(
                "No GitHub-installed plugins to check. Enter owner/repo below to install or update."
                    .into(),
            );
        }
    }

    fn advance_plugin_update_check(&mut self) -> bool {
        let Some((id, src)) = self.pending_plugin_updates.pop_front() else {
            return false;
        };
        self.info = Some(format!("Checking updates for {id}…"));
        self.begin_github_plugin_install(src);
        true
    }

    /// Command: installs the selected `.tmplugin` / `.zip` file.
    pub fn begin_plugin_install(&mut self) {
        let sel = self.explorer.active().selected_paths();
        let [file] = sel.as_slice() else {
            self.notice = Some("Select a plugin file (.tmplugin or .zip) first".into());
            return;
        };
        if !file.is_file() || !is_plugin_archive(file) {
            self.notice = Some("Select a plugin file (.tmplugin or .zip) first".into());
            return;
        }
        let (package, staging, plugins) =
            (file.clone(), self.next_staging_dir(), self.plugins_dir());
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-plugin-stage", move || {
            let result = stage(&package, &staging, &plugins);
            let _ = tx.send(Msg::PluginStaged(result));
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.notice = Some("Could not start the install".into());
        }
    }

    pub(crate) fn plugin_staged(&mut self, result: Result<Staged, String>) {
        match result {
            Ok(s) => {
                let same_version = s.replaces.is_some()
                    && self
                        .plugins
                        .as_ref()
                        .and_then(|h| h.info().into_iter().find(|p| p.id == s.id))
                        .is_some_and(|p| p.version == s.version);
                if same_version {
                    self.cleanup_staged_dir(&s);
                    if !self.advance_plugin_update_check() {
                        self.info = Some(format!("{} {} is already up to date", s.name, s.version));
                    }
                } else if let Some(prev) = self.plugin_install.replace(s) {
                    self.cleanup_staged_dir(&prev);
                }
            }
            Err(e) => {
                self.notice = Some(format!("Plugin not installed: {e}"));
                let _ = self.advance_plugin_update_check();
            }
        }
    }

    pub fn confirm_plugin_install(&mut self) {
        let Some(staged) = self.plugin_install.take() else {
            return;
        };
        match install(&staged, &self.plugins_dir()) {
            Ok(()) => {
                self.cleanup_staged_dir(&staged);
                if let Some(src) = staged.source {
                    self.settings.plugin_sources.insert(staged.id.clone(), src);
                    self.save_settings();
                }
                let dir = self.plugins_dir();
                self.start_plugins(&dir);
                self.info = Some(format!("Installed {} {}", staged.name, staged.version));
                let _ = self.advance_plugin_update_check();
            }
            Err(e) => self.notice = Some(e),
        }
    }

    pub fn cancel_plugin_install(&mut self) {
        if let Some(s) = self.plugin_install.take() {
            self.cleanup_staged_dir(&s);
        }
        let _ = self.advance_plugin_update_check();
    }

    /// Packs an installed plugin into a `.tmplugin` file in the open folder, to share.
    pub fn share_plugin(&mut self, id: &str) {
        let Some(info) = self
            .plugins
            .as_ref()
            .and_then(|h| h.info().into_iter().find(|p| p.id == id))
        else {
            return;
        };
        let dir = self.plugins_dir().join(&info.id);
        let folder = self.explorer.active().path().to_path_buf();
        let mut dest = folder.join(format!("{}-{}.tmplugin", info.id, info.version));
        let mut n = 2;
        while dest.exists() {
            dest = folder.join(format!("{}-{}-{n}.tmplugin", info.id, info.version));
            n += 1;
        }
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let spawned = rune::task::spawn("trailmix-plugin-share", move || {
            let result = trailmix_archive::compress(
                std::slice::from_ref(&dir),
                &dest,
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .map(|_| dest.clone())
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::PluginShared(result));
            if let Some(w) = &waker {
                w();
            }
        });
        if spawned.is_err() {
            self.notice = Some("Could not start packing the plugin".into());
        }
    }

    pub(crate) fn plugin_shared(&mut self, result: Result<PathBuf, String>) {
        match result {
            Ok(p) => {
                self.info = Some(format!(
                    "Packed into {}; send that file to share the plugin",
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ));
                self.dispatch(trailmix_explorer::Command::Refresh);
            }
            Err(e) => self.notice = Some(format!("Could not pack the plugin: {e}")),
        }
    }
}

pub fn dialog(s: &App, window: (f32, f32)) -> rune::El {
    let Some(p) = &s.plugin_install else {
        return el().key("pinstall-none");
    };
    let k = &s.theme.tokens;
    let w = (window.0 - 32.0).clamp(300.0, 480.0);
    let (x, y) = crate::ui::dialog_origin(
        s,
        "pinstall",
        ((window.0 - w) / 2.0, (window.1 / 2.0 - 170.0).max(24.0)),
        (w, 300.0),
        window,
    );
    let mut body = col()
        .key("pinstall")
        .role("dialog")
        .label("Install plugin")
        .absolute(x, y)
        .w(w)
        .px(18.0)
        .py(16.0)
        .gap(8.0)
        .radius(12.0)
        .fill(crate::glass::fill(
            s,
            &k.bg_elevated,
            crate::glass::Surface::Elevated,
        ))
        .backdrop_blur(crate::glass::blur(s))
        .child(crate::ui::drag_handle(
            text(format!("Install {} {}?", p.name, p.version))
                .font(type_::TITLE)
                .color(c(&k.text_primary))
                .wrap_anywhere(),
            "pinstall",
        ))
        .child(
            text(format!(
                "Adds {} command(s){}. It runs in a sandbox and can only:",
                p.commands,
                if p.columns > 0 {
                    format!(" and {} column(s)", p.columns)
                } else {
                    String::new()
                }
            ))
            .color(c(&k.text_secondary))
            .wrap(),
        );
    if p.permissions.is_empty() {
        body = body.child(text("• nothing beyond adding commands").color(c(&k.text_primary)));
    }
    for perm in &p.permissions {
        body = body.child(
            text(format!("• {}", describe(perm)))
                .color(c(&k.text_primary))
                .wrap(),
        );
    }
    if p.replaces.is_some() {
        body = body.child(
            text("A plugin with this id is installed; it will be replaced.")
                .color(c(&k.danger_text))
                .wrap(),
        );
    }
    body = body.child(
        row()
            .gap(8.0)
            .child(spacer())
            .child(small_chip(
                k,
                "pinstall-cancel".into(),
                "Cancel",
                false,
                |s| s.cancel_plugin_install(),
            ))
            .child(small_chip(k, "pinstall-ok".into(), "Install", true, |s| {
                s.confirm_plugin_install()
            })),
    );
    scrim(s, "pinstall-layer", window)
        .modal(true, |s: &mut App| s.cancel_plugin_install())
        .child(crate::glass::float(s, body, 12.0, w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("trailmix-demo-pi-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn make_package(root: &Path, id: &str, with_wasm: bool) -> PathBuf {
        let src = root.join("src").join(id);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            format!("id = \"{id}\"\nname = \"Pkg\"\nversion = \"1.2\"\napi_version = 1\nentry = \"p.wasm\"\npermissions = [\"clipboard\"]\n[[commands]]\nid = \"{id}.go\"\ntitle = \"Go\"\n"),
        )
        .unwrap();
        if with_wasm {
            std::fs::write(src.join("p.wasm"), "(module)").unwrap();
        }
        let out = root.join(format!("{id}.tmplugin"));
        trailmix_archive::compress(&[src], &out, &AtomicBool::new(false), &mut |_| {}).unwrap();
        out
    }

    #[test]
    fn a_packed_plugin_is_checked_then_installed_and_replaces_an_older_copy() {
        let r = scratch("ok");
        let pkg = make_package(&r, "shared", true);
        let plugins = r.join("plugins");
        let staged = stage(&pkg, &r.join("stage"), &plugins).unwrap();
        assert_eq!(
            (staged.id.as_str(), staged.version.as_str(), staged.commands),
            ("shared", "1.2", 1)
        );
        assert_eq!(staged.permissions, ["clipboard"]);
        assert!(staged.replaces.is_none());
        install(&staged, &plugins).unwrap();
        assert!(plugins.join("shared/plugin.toml").is_file());
        // Installing the same package again says it replaces, and still works.
        let again = stage(&pkg, &r.join("stage2"), &plugins).unwrap();
        assert_eq!(again.replaces.as_deref(), Some("shared"));
        install(&again, &plugins).unwrap();
        assert!(plugins.join("shared/p.wasm").is_file());
        assert!(!plugins.join(".shared.old").exists());
    }

    #[test]
    fn packages_without_a_module_or_a_manifest_are_refused_and_leave_nothing() {
        let r = scratch("bad");
        let pkg = make_package(&r, "nomod", false);
        let err = stage(&pkg, &r.join("stage"), &r.join("plugins")).unwrap_err();
        assert!(err.contains("missing"), "{err}");
        assert!(!r.join("stage").exists(), "staging is cleaned up");
        let junk = r.join("junk.tmplugin");
        std::fs::write(&junk, "not a zip").unwrap();
        assert!(stage(&junk, &r.join("stage"), &r.join("plugins")).is_err());
        // A built-in name is refused by the manifest rules.
        let pkg = make_package(&r, "file", true);
        assert!(stage(&pkg, &r.join("stage"), &r.join("plugins")).is_err());
    }

    #[test]
    fn stage_refuses_rar_and_oversized_entry_count_packages() {
        let r = scratch("limits");
        let rar = r.join("bad.rar");
        std::fs::write(&rar, "Rar!").unwrap();
        let err = stage(&rar, &r.join("s-rar"), &r.join("plugins")).unwrap_err();
        assert!(err.contains(".tmplugin"), "{err}");

        // More than MAX_STAGED_ENTRIES files in a valid zip must be rejected before extraction.
        let many_dir = r.join("many");
        std::fs::create_dir_all(&many_dir).unwrap();
        for i in 0..270 {
            std::fs::write(many_dir.join(format!("f{i}.txt")), "x").unwrap();
        }
        let many_pkg = r.join("many.tmplugin");
        trailmix_archive::compress(&[many_dir], &many_pkg, &AtomicBool::new(false), &mut |_| {})
            .unwrap();
        let err = stage(&many_pkg, &r.join("s-many"), &r.join("plugins")).unwrap_err();
        assert!(err.contains("too many entries"), "{err}");
    }
}
