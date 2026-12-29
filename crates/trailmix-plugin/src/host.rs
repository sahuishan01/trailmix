//! Finds plugins, keeps their state and runs their commands, each on its own worker thread.
//! The host never waits for a plugin: results arrive later through the `sink`.

use crate::manifest::{MAX_MANIFEST_BYTES, Manifest, Permission};
use crate::runtime::{self, Action, Running};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use trailmix_commands::ExtraCommand;

/// After this many failures in one session the plugin is switched off until restart.
pub const FAILURE_LIMIT: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Listed, but no code has been read or run yet.
    Unloaded,
    Running,
    /// The last call failed; the next command starts a fresh instance.
    Failed(String),
    /// Too many failures; off until the app restarts.
    Tripped(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// What a command asked for. `denied` names requests dropped for lack of permission.
    Actions {
        plugin: String,
        actions: Vec<Action>,
        denied: Vec<String>,
        logs: Vec<String>,
    },
    /// Cells for a column: `values[i]` belongs to `paths[i]`.
    Columns {
        plugin: String,
        column: String,
        paths: Vec<String>,
        values: Vec<String>,
    },
    /// A superseded column batch was skipped before running, so the caller can clear pending marks.
    ColumnsDropped {
        plugin: String,
        column: String,
        paths: Vec<String>,
    },
    Failed {
        plugin: String,
        error: String,
    },
    /// Too many failures: the plugin's commands are no longer available.
    Tripped {
        plugin: String,
        reason: String,
    },
}

/// What the app tells a plugin about where the user is. Parts are only sent if permitted.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub cwd: String,
    pub selection: Vec<String>,
    pub via: Via,
    /// The shortcut that fired the command, when `via` is `Shortcut`.
    pub chord: Option<String>,
}

/// How a command was started, so a plugin can tell its own shortcut from a menu click.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Via {
    #[default]
    Palette,
    Shortcut,
    Menu,
}

impl Via {
    fn name(self) -> &'static str {
        match self {
            Via::Palette => "palette",
            Via::Shortcut => "shortcut",
            Via::Menu => "menu",
        }
    }
}

/// Most paths sent in one column request.
pub const MAX_COLUMN_PATHS: usize = 200;

/// A column a plugin offers, for the list.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnInfo {
    pub id: String,
    pub title: String,
    pub width: f32,
    pub right: bool,
}

#[derive(Debug)]
pub struct Problem {
    pub dir: PathBuf,
    pub error: String,
}

#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub permissions: Vec<&'static str>,
    pub commands: usize,
    pub columns: Vec<ColumnInfo>,
    pub enabled: bool,
    pub status: Status,
}

/// A command's actions and the log lines it wrote.
type Answer = (Vec<Action>, Vec<String>);

/// What a finished request produced.
enum Done {
    Actions(Answer),
    Cells {
        column: String,
        paths: Vec<String>,
        values: Vec<String>,
    },
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

struct Shared {
    engine: Mutex<Option<wasmtime::Engine>>,
    sink: Sink,
    theme: Mutex<Option<String>>,
}

impl Shared {
    fn engine(&self) -> Result<wasmtime::Engine, String> {
        let mut slot = lock(&self.engine);
        if let Some(eng) = slot.as_ref() {
            return Ok(eng.clone());
        }
        let eng = runtime::engine()?;
        *slot = Some(eng.clone());
        Ok(eng)
    }
}

enum Req {
    Command {
        json: String,
        allowed_roots: Vec<PathBuf>,
    },
    Columns {
        column: String,
        paths: Vec<String>,
    },
    Theme(String),
}

struct Plugin {
    manifest: Manifest,
    dir: PathBuf,
    enabled: AtomicBool,
    failures: AtomicU32,
    status: Mutex<Status>,
    worker: Mutex<Option<Sender<Req>>>,
}

pub struct Host {
    plugins: Vec<Arc<Plugin>>,
    shared: Arc<Shared>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A poisoned lock only means another thread panicked; the data is still usable.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Host {
    /// Reads every `*/plugin.toml` under `dir`. Nothing else is opened. `disabled` lists ids the
    /// user switched off.
    pub fn scan(dir: &Path, disabled: &[String], sink: Sink) -> (Host, Vec<Problem>) {
        let shared = Arc::new(Shared {
            engine: Mutex::new(None),
            sink,
            theme: Mutex::new(None),
        });
        let mut host = Host {
            plugins: Vec::new(),
            shared,
        };
        let mut problems = Vec::new();
        let Ok(rd) = std::fs::read_dir(dir) else {
            return (host, problems);
        };
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            let file = d.join("plugin.toml");
            if !file.is_file() {
                continue;
            }
            match read_manifest(&file) {
                Ok(m) => {
                    if host.plugins.iter().any(|p| p.manifest.id == m.id) {
                        problems.push(Problem {
                            dir: d,
                            error: format!("another plugin already uses the id `{}`", m.id),
                        });
                        continue;
                    }
                    let enabled = !disabled.contains(&m.id);
                    host.plugins.push(Arc::new(Plugin {
                        manifest: m,
                        dir: d,
                        enabled: AtomicBool::new(enabled),
                        failures: AtomicU32::new(0),
                        status: Mutex::new(Status::Unloaded),
                        worker: Mutex::new(None),
                    }));
                }
                Err(error) => problems.push(Problem { dir: d, error }),
            }
        }
        (host, problems)
    }

    pub fn info(&self) -> Vec<PluginInfo> {
        self.plugins
            .iter()
            .map(|p| PluginInfo {
                id: p.manifest.id.clone(),
                name: p.manifest.name.clone(),
                version: p.manifest.version.clone(),
                permissions: p.manifest.permissions.iter().map(|x| x.name()).collect(),
                commands: p.manifest.commands.len(),
                columns: p.manifest.columns.iter().map(column_info).collect(),
                enabled: p.enabled.load(Ordering::Relaxed),
                status: lock(&p.status).clone(),
            })
            .collect()
    }

    /// Commands of plugins that are switched on and not tripped.
    pub fn commands(&self) -> Vec<ExtraCommand> {
        self.plugins
            .iter()
            .filter(|p| {
                p.enabled.load(Ordering::Relaxed) && !matches!(*lock(&p.status), Status::Tripped(_))
            })
            .flat_map(|p| p.manifest.commands.iter().cloned())
            .collect()
    }

    /// Columns of plugins that are switched on, not tripped, and allowed to see the files.
    pub fn columns(&self) -> Vec<ColumnInfo> {
        self.plugins
            .iter()
            .filter(|p| {
                p.enabled.load(Ordering::Relaxed)
                    && p.manifest.has(Permission::Columns)
                    && !matches!(*lock(&p.status), Status::Tripped(_))
            })
            .flat_map(|p| p.manifest.columns.iter().map(column_info))
            .collect()
    }

    /// Asks for the cells of `column` for `paths` (at most `MAX_COLUMN_PATHS`). Returns at once;
    /// the answer comes as `Event::Columns`. A newer request for the same column replaces one
    /// that has not started, so scrolling quickly never queues stale work.
    pub fn request_columns(&self, column: &str, paths: Vec<String>) -> Result<(), String> {
        let p = self
            .plugins
            .iter()
            .find(|p| p.manifest.columns.iter().any(|c| c.id == column))
            .ok_or_else(|| format!("no plugin provides the column `{column}`"))?;
        if !p.enabled.load(Ordering::Relaxed) || !p.manifest.has(Permission::Columns) {
            return Err("that column is switched off".into());
        }
        if matches!(*lock(&p.status), Status::Tripped(_)) {
            return Err("that plugin is off for this session".into());
        }
        let mut paths = paths;
        paths.truncate(MAX_COLUMN_PATHS);
        self.send(
            p,
            Req::Columns {
                column: column.to_string(),
                paths,
            },
        )
    }

    pub fn set_enabled(&self, id: &str, on: bool) {
        if let Some(p) = self.plugins.iter().find(|p| p.manifest.id == id) {
            p.enabled.store(on, Ordering::Relaxed);
            if !on {
                // Closing the channel ends the worker, which drops the instance and its memory.
                *lock(&p.worker) = None;
                *lock(&p.status) = Status::Unloaded;
            }
        }
    }

    /// Stops every running plugin worker and drops the shared WASM engine to reclaim memory.
    /// Plugins reload transparently on their next command or column request.
    pub fn unload_all(&self) {
        for p in &self.plugins {
            *lock(&p.worker) = None;
            let mut st = lock(&p.status);
            if !matches!(*st, Status::Tripped(_)) {
                *st = Status::Unloaded;
            }
        }
        *lock(&self.shared.engine) = None;
    }

    /// Stops the worker for the plugin owning `column` if it has no other active columns.
    pub fn unload_column_owner(&self, column: &str, still_shown: &[String]) {
        let mut any_live = false;
        for p in &self.plugins {
            let owns = p.manifest.columns.iter().any(|c| c.id == column);
            let keeps_col = p
                .manifest
                .columns
                .iter()
                .any(|c| still_shown.iter().any(|s| s == &c.id));
            if owns && !keeps_col {
                *lock(&p.worker) = None;
                let mut st = lock(&p.status);
                if !matches!(*st, Status::Tripped(_)) {
                    *st = Status::Unloaded;
                }
            }
            if lock(&p.worker).is_some() {
                any_live = true;
            }
        }
        if !any_live {
            *lock(&self.shared.engine) = None;
        }
    }

    /// Whether `command` belongs to a plugin.
    pub fn owns(&self, command: &str) -> bool {
        self.plugins
            .iter()
            .any(|p| p.manifest.commands.iter().any(|c| c.id == command))
    }

    /// Starts `command` and returns at once. The answer comes through the sink.
    pub fn run_command(&self, command: &str, ctx: &Context) -> Result<(), String> {
        let p = self
            .plugins
            .iter()
            .find(|p| p.manifest.commands.iter().any(|c| c.id == command))
            .ok_or_else(|| format!("no plugin provides `{command}`"))?;
        if !p.enabled.load(Ordering::Relaxed) {
            return Err(format!("{} is switched off", p.manifest.name));
        }
        if let Status::Tripped(why) = &*lock(&p.status) {
            return Err(format!(
                "{} is off for this session: {why}",
                p.manifest.name
            ));
        }
        let mut req = serde_json::json!({
            "api": crate::manifest::API_VERSION,
            "command": command,
            "via": ctx.via.name(),
        });
        if let Some(ch) = &ctx.chord {
            req["chord"] = ch.clone().into();
        }
        let mut allowed_roots = Vec::new();
        if p.manifest.has(Permission::Cwd) {
            req["cwd"] = ctx.cwd.clone().into();
            if !ctx.cwd.is_empty() {
                allowed_roots.push(PathBuf::from(&ctx.cwd));
            }
        }
        if p.manifest.has(Permission::Selection) {
            req["selection"] = ctx.selection.clone().into();
            for s in &ctx.selection {
                if !s.is_empty() {
                    allowed_roots.push(PathBuf::from(s));
                }
            }
        }
        self.send(
            p,
            Req::Command {
                json: req.to_string(),
                allowed_roots,
            },
        )
    }

    /// Remembers the theme (JSON) and tells every plugin that is already running. Plugins that
    /// start later get it when they start.
    pub fn push_theme(&self, json: &str) {
        *lock(&self.shared.theme) = Some(json.to_string());
        for p in &self.plugins {
            let live = lock(&p.worker).clone();
            if let Some(tx) = live {
                let _ = tx.send(Req::Theme(json.to_string()));
            }
        }
    }

    fn send(&self, p: &Arc<Plugin>, req: Req) -> Result<(), String> {
        let mut slot = lock(&p.worker);
        if let Some(tx) = slot.as_ref() {
            match tx.send(req) {
                Ok(()) => return Ok(()),
                // The worker is gone; start a new one below.
                Err(e) => {
                    *slot = None;
                    return self.start_worker(p, &mut slot, e.0);
                }
            }
        }
        self.start_worker(p, &mut slot, req)
    }

    fn start_worker(
        &self,
        p: &Arc<Plugin>,
        slot: &mut Option<Sender<Req>>,
        first: Req,
    ) -> Result<(), String> {
        let (tx, rx) = channel::<Req>();
        let (plugin, shared) = (p.clone(), self.shared.clone());
        std::thread::Builder::new()
            .name(format!("plugin-{}", p.manifest.id))
            .spawn(move || worker(plugin, shared, rx))
            .map_err(|e| format!("cannot start the plugin's thread: {e}"))?;
        tx.send(first)
            .map_err(|_| "the plugin's thread stopped at once".to_string())?;
        *slot = Some(tx);
        Ok(())
    }
}

fn column_info(c: &crate::manifest::Column) -> ColumnInfo {
    ColumnInfo {
        id: c.id.clone(),
        title: c.title.clone(),
        width: c.width,
        right: c.right,
    }
}

fn read_manifest(file: &Path) -> Result<Manifest, String> {
    let meta = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "plugin.toml is larger than {} KiB",
            MAX_MANIFEST_BYTES >> 10
        ));
    }
    let src = std::fs::read_to_string(file).map_err(|e| format!("cannot read plugin.toml: {e}"))?;
    Manifest::parse(&src)
}

/// Resolves the entry file and refuses anything that ends up outside the plugin's folder
/// (a symlink, say).
fn entry_path(p: &Plugin) -> Result<PathBuf, String> {
    let base = p.dir.canonicalize().map_err(|e| e.to_string())?;
    let full = base
        .join(&p.manifest.entry)
        .canonicalize()
        .map_err(|e| format!("cannot find {}: {e}", p.manifest.entry.display()))?;
    if !full.starts_with(&base) {
        return Err("the plugin's `entry` points outside its folder".into());
    }
    Ok(full)
}

fn load_instance(p: &Plugin, shared: &Shared) -> Result<Running, String> {
    let engine = shared.engine()?;
    let module = runtime::load(&engine, &entry_path(p)?)?;
    let mut running = Running::start(&engine, &module, p.manifest.has(Permission::FsStats))?;
    // A plugin that starts after the theme was set still learns it.
    let theme = lock(&shared.theme).clone();
    if let Some(t) = theme {
        running.theme(&t)?;
    }
    Ok(running)
}

fn worker(p: Arc<Plugin>, shared: Arc<Shared>, rx: std::sync::mpsc::Receiver<Req>) {
    let id = p.manifest.id.clone();
    let mut instance: Option<Running> = None;
    let fail = |instance: &mut Option<Running>, error: String| -> bool {
        // Drop the instance: whatever state it was in is not trusted any more.
        *instance = None;
        let n = p.failures.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= FAILURE_LIMIT {
            let reason = format!("{error} (failed {n} times)");
            *lock(&p.status) = Status::Tripped(reason.clone());
            (shared.sink)(Event::Tripped {
                plugin: id.clone(),
                reason,
            });
            true
        } else {
            *lock(&p.status) = Status::Failed(error.clone());
            (shared.sink)(Event::Failed {
                plugin: id.clone(),
                error,
            });
            false
        }
    };
    let mut pending: std::collections::VecDeque<Req> = Default::default();
    loop {
        if pending.is_empty() {
            match rx.recv() {
                Ok(r) => pending.push_back(r),
                Err(_) => return,
            }
        }
        while let Ok(r) = rx.try_recv() {
            pending.push_back(r);
        }
        let Some(req) = pending.pop_front() else {
            continue;
        };
        // A column request that a newer one for the same column has overtaken is not worth
        // running: tell the app which paths were skipped so it can re-request them on scroll-back.
        if let Req::Columns { column, paths } = &req
            && pending
                .iter()
                .any(|r| matches!(r, Req::Columns { column: c, .. } if c == column))
        {
            (shared.sink)(Event::ColumnsDropped {
                plugin: id.clone(),
                column: column.clone(),
                paths: paths.clone(),
            });
            continue;
        }
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<Option<Done>, String> {
            if instance.is_none() {
                instance = Some(load_instance(&p, &shared)?);
                *lock(&p.status) = Status::Running;
            }
            let inst = instance.as_mut().expect("just loaded");
            match &req {
                Req::Command {
                    json,
                    allowed_roots,
                } => inst
                    .command(json, allowed_roots)
                    .map(|a| Some(Done::Actions(a))),
                Req::Theme(json) => inst.theme(json).map(|_| None),
                Req::Columns { column, paths } => {
                    let json = serde_json::json!({
                        "api": crate::manifest::API_VERSION,
                        "column": column,
                        "paths": paths,
                    })
                    .to_string();
                    let roots: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
                    inst.columns(&json, paths.len(), &roots).map(|values| {
                        Some(Done::Cells {
                            column: column.clone(),
                            paths: paths.clone(),
                            values,
                        })
                    })
                }
            }
        }));
        let outcome = match result {
            Ok(r) => r,
            Err(_) => Err("the plugin host panicked".to_string()),
        };
        match outcome {
            Ok(Some(Done::Cells {
                column,
                paths,
                values,
            })) => (shared.sink)(Event::Columns {
                plugin: id.clone(),
                column,
                paths,
                values,
            }),
            Ok(Some(Done::Actions((actions, logs)))) => {
                let (allowed, denied) = filter(&p.manifest, actions);
                (shared.sink)(Event::Actions {
                    plugin: id.clone(),
                    actions: allowed,
                    denied,
                    logs,
                });
            }
            Ok(None) => {}
            Err(e) => {
                if fail(&mut instance, e) {
                    return;
                }
            }
        }
    }
}

/// Keeps the actions the manifest allows; names the rest.
fn filter(m: &Manifest, actions: Vec<Action>) -> (Vec<Action>, Vec<String>) {
    let mut ok = Vec::new();
    let mut denied = Vec::new();
    for a in actions {
        let (perm, name) = match &a {
            Action::Notify { .. } => (Permission::Notify, "notify"),
            Action::Copy { .. } => (Permission::Clipboard, "clipboard"),
            Action::Navigate { .. } => (Permission::Navigate, "navigate"),
            Action::OpenWebView { .. } | Action::CloseWebView => (Permission::Webview, "webview"),
            Action::OpenDiskAnalyzer { .. } => (Permission::FsStats, "fs_stats"),
            Action::OpenUi { .. } | Action::CloseUi => (Permission::Ui, "ui"),
        };
        if m.has(perm) {
            ok.push(a);
        } else if !denied.iter().any(|d| d == name) {
            denied.push(name.to_string());
        }
    }
    (ok, denied)
}
