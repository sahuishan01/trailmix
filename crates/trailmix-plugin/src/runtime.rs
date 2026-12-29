//! One running wasm instance, with its limits. Everything here can fail; the caller treats any
//! error as "this instance is gone".

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use wasmtime::{
    Caller, Config, Engine, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder,
};

/// Wasm instructions one call may run, roughly. Enough for real work, small enough to stop a
/// runaway loop in well under a second.
pub const FUEL_PER_CALL: u64 = 300_000_000;
pub const MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_WASM_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_REPLY_BYTES: usize = 1024 * 1024;
/// Longest text a column cell keeps.
pub const MAX_CELL_CHARS: usize = 80;
const MAX_LOG_LINES: usize = 100;
const MAX_LOG_BYTES: usize = 2048;
const MAX_STAT_PATH_BYTES: usize = 4096;
pub const MAX_ACTIONS_PER_CALL: usize = 8;
pub const MAX_STAT_CALLS_PER_CALL: u32 = 256;
pub const MAX_STAT_ENTRIES_PER_CALL: usize = 25_000;
pub const MAX_STAT_ENTRIES_PER_PATH: usize = 2_000;
pub const MAX_STAT_TIME_PER_CALL: std::time::Duration = std::time::Duration::from_millis(500);
pub const MAX_STAT_TIME_PER_PATH: std::time::Duration = std::time::Duration::from_millis(40);

/// Returns true when `path` is not a symlink and canonicalizes inside at least one allowed root.
fn path_within_roots(path: &Path, roots: &[PathBuf]) -> bool {
    if roots.is_empty() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return false;
    }
    let Ok(canon) = std::fs::canonicalize(path) else {
        return false;
    };
    roots.iter().any(|r| canon.starts_with(r))
}

/// Returns the byte size of a file or directory (bounded walk, skipping symlinks).
/// Returns `None` if unreadable, symlink, or if the per-path / per-call budget runs out
/// (never returning a misleading partial sum).
fn stat_size_bounded(
    path: &Path,
    entries_left: &mut usize,
    deadline: std::time::Instant,
) -> Option<u64> {
    if *entries_left == 0 || std::time::Instant::now() >= deadline {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    if meta.is_file() {
        return Some(meta.len());
    }
    if !meta.is_dir() {
        return None;
    }
    let mut total: u64 = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if *entries_left == 0 || std::time::Instant::now() >= deadline {
            return None;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if *entries_left == 0 || std::time::Instant::now() >= deadline {
                return None;
            }
            *entries_left -= 1;
            let p = entry.path();
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_file() {
                total = total.saturating_add(m.len());
            } else if m.is_dir() {
                stack.push(p);
            }
        }
    }
    Some(total)
}

/// The root cause only: a trap's own text is a backtrace, its cause says what happened.
fn why(e: wasmtime::Error) -> String {
    e.root_cause().to_string()
}

pub fn engine() -> Result<Engine, String> {
    let mut cfg = Config::new();
    cfg.consume_fuel(true);
    cfg.cranelift_opt_level(wasmtime::OptLevel::None);
    cfg.memory_reservation(4 * 1024 * 1024);
    cfg.memory_guard_size(64 * 1024);
    cfg.memory_init_cow(false);
    Engine::new(&cfg).map_err(|e| e.to_string())
}

struct Ctx {
    limits: StoreLimits,
    logs: Vec<String>,
    stat_calls: u32,
    stat_entries: usize,
    stat_deadline: std::time::Instant,
    allowed_roots: Vec<PathBuf>,
}

/// Maximum total declarative UI nodes a plugin may send in a single `OpenUi` action.
pub const MAX_UI_NODES: usize = 1024;
/// Maximum nesting depth for declarative plugin UI trees.
pub const MAX_UI_DEPTH: usize = 16;

/// Declarative UI tree node rendered natively by Trailmix on behalf of a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiNode {
    Text {
        text: String,
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        mono: bool,
    },
    Row {
        #[serde(default)]
        gap: u16,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Col {
        #[serde(default)]
        gap: u16,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Button {
        label: String,
        action: String,
        #[serde(default)]
        primary: bool,
        #[serde(default)]
        danger: bool,
    },
    Bar {
        /// 0..=1000 permille fill (0.0% .. 100.0%).
        permille: u16,
        #[serde(default)]
        color_index: u8,
    },
    Divider,
}

impl UiNode {
    /// Checks that `nodes` stay within `MAX_UI_NODES` and `MAX_UI_DEPTH`.
    pub fn validate_tree(nodes: &[UiNode]) -> Result<(), String> {
        fn walk(nodes: &[UiNode], depth: usize, count: &mut usize) -> Result<(), String> {
            if depth > MAX_UI_DEPTH {
                return Err(format!("plugin UI exceeds max depth ({MAX_UI_DEPTH})"));
            }
            for n in nodes {
                *count += 1;
                if *count > MAX_UI_NODES {
                    return Err(format!("plugin UI exceeds max nodes ({MAX_UI_NODES})"));
                }
                match n {
                    UiNode::Row { children, .. } | UiNode::Col { children, .. } => {
                        walk(children, depth + 1, count)?;
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        let mut count = 0;
        walk(nodes, 0, &mut count)
    }
}

/// What a plugin asks the app to do. The app checks each against the manifest's permissions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Notify {
        text: String,
    },
    Copy {
        text: String,
    },
    Navigate {
        path: String,
    },
    #[serde(rename = "open_webview")]
    OpenWebView {
        url: String,
    },
    #[serde(rename = "close_webview")]
    CloseWebView,
    #[serde(rename = "open_disk_analyzer")]
    OpenDiskAnalyzer {
        path: String,
    },
    #[serde(rename = "open_ui")]
    OpenUi {
        title: String,
        #[serde(default)]
        subtitle: Option<String>,
        #[serde(default)]
        body: Vec<UiNode>,
    },
    #[serde(rename = "close_ui")]
    CloseUi,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    #[serde(default)]
    actions: Vec<Action>,
}

pub struct Running {
    store: Store<Ctx>,
    instance: Instance,
    memory: Memory,
}

/// Reads and compiles the wasm file at `path` (already known to be inside the plugin folder).
pub fn load(engine: &Engine, path: &Path) -> Result<Module, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > MAX_WASM_BYTES {
        return Err(format!(
            "{} is larger than {} MiB",
            path.display(),
            MAX_WASM_BYTES >> 20
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Module::new(engine, &bytes).map_err(|e| format!("not a valid plugin module: {e}"))
}

impl Running {
    /// Instantiates with only the imports this app offers. A module asking for anything else
    /// (files, network, clock, WASI) fails here, before any of its code runs.
    pub fn start(
        engine: &Engine,
        module: &Module,
        allow_fs_stats: bool,
    ) -> Result<Running, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY_BYTES)
            .memories(1)
            .tables(1)
            .table_elements(10_000)
            .instances(1)
            .trap_on_grow_failure(false)
            .build();
        let mut store = Store::new(
            engine,
            Ctx {
                limits,
                logs: Vec::new(),
                stat_calls: 0,
                stat_entries: 0,
                stat_deadline: std::time::Instant::now() + MAX_STAT_TIME_PER_CALL,
                allowed_roots: Vec::new(),
            },
        );
        store.limiter(|c| &mut c.limits);
        store.set_fuel(FUEL_PER_CALL).map_err(|e| e.to_string())?;
        let mut linker: Linker<Ctx> = Linker::new(engine);
        linker
            .func_wrap(
                "host",
                "log",
                |mut caller: Caller<'_, Ctx>, ptr: i32, len: i32| {
                    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory())
                    else {
                        return;
                    };
                    let (ptr, len) = (
                        ptr as u32 as usize,
                        (len as u32 as usize).min(MAX_LOG_BYTES),
                    );
                    let line = mem
                        .data(&caller)
                        .get(ptr..ptr.saturating_add(len))
                        .map(|b| String::from_utf8_lossy(b).into_owned());
                    if let Some(line) = line {
                        let logs = &mut caller.data_mut().logs;
                        if logs.len() < MAX_LOG_LINES {
                            logs.push(line);
                        }
                    }
                },
            )
            .map_err(|e| e.to_string())?;
        if allow_fs_stats {
            linker
                .func_wrap(
                    "host",
                    "stat_size",
                    |mut caller: Caller<'_, Ctx>, ptr: i32, len: i32| -> i64 {
                        if len <= 0 || len as usize > MAX_STAT_PATH_BYTES {
                            return -1;
                        }
                        let (call_left, call_deadline) = {
                            let ctx = caller.data_mut();
                            if ctx.stat_calls >= MAX_STAT_CALLS_PER_CALL
                                || ctx.stat_entries >= MAX_STAT_ENTRIES_PER_CALL
                                || std::time::Instant::now() >= ctx.stat_deadline
                            {
                                return -1;
                            }
                            ctx.stat_calls += 1;
                            (
                                MAX_STAT_ENTRIES_PER_CALL - ctx.stat_entries,
                                ctx.stat_deadline,
                            )
                        };
                        let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory())
                        else {
                            return -1;
                        };
                        let (start, len) = (ptr as u32 as usize, len as usize);
                        let Some(bytes) = mem.data(&caller).get(start..start.saturating_add(len))
                        else {
                            return -1;
                        };
                        let Ok(path_str) = std::str::from_utf8(bytes) else {
                            return -1;
                        };
                        let target = Path::new(path_str);
                        if !path_within_roots(target, &caller.data().allowed_roots) {
                            return -1;
                        }
                        // Cap each individual path so one massive directory cannot starve the
                        // rest of a column batch.
                        let path_cap = call_left.min(MAX_STAT_ENTRIES_PER_PATH);
                        let mut left = path_cap;
                        let path_deadline =
                            call_deadline.min(std::time::Instant::now() + MAX_STAT_TIME_PER_PATH);
                        let out = stat_size_bounded(target, &mut left, path_deadline)
                            .map(|s| s.min(i64::MAX as u64) as i64)
                            .unwrap_or(-1);
                        let used = path_cap - left;
                        caller.data_mut().stat_entries =
                            caller.data().stat_entries.saturating_add(used);
                        out
                    },
                )
                .map_err(|e| e.to_string())?;
        }
        let instance = linker
            .instantiate(&mut store, module)
            .map_err(|e| format!("cannot start: {}", e.root_cause()))?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or("the plugin exports no `memory`")?;
        Ok(Running {
            store,
            instance,
            memory,
        })
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(i32, i32), String> {
        let alloc = self
            .instance
            .get_typed_func::<i32, i32>(&mut self.store, "alloc")
            .map_err(|_| "the plugin exports no `alloc(i32) -> i32`".to_string())?;
        let len = i32::try_from(bytes.len()).map_err(|_| "message too large".to_string())?;
        let ptr = alloc.call(&mut self.store, len).map_err(why)?;
        if ptr < 0 {
            return Err("the plugin's `alloc` failed".to_string());
        }
        let start = ptr as u32 as usize;
        self.memory
            .write(&mut self.store, start, bytes)
            .map_err(|_| "the plugin's `alloc` returned a bad pointer".to_string())?;
        Ok((ptr, len))
    }

    fn refuel(&mut self, roots: &[PathBuf]) -> Result<(), String> {
        let ctx = self.store.data_mut();
        ctx.stat_calls = 0;
        ctx.stat_entries = 0;
        ctx.stat_deadline = std::time::Instant::now() + MAX_STAT_TIME_PER_CALL;
        ctx.allowed_roots = roots
            .iter()
            .filter_map(|p| std::fs::canonicalize(p).ok())
            .collect();
        self.store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|e| e.to_string())
    }

    /// Runs `on_command` with a JSON request and returns the actions it asks for.
    pub fn command(
        &mut self,
        request: &str,
        allowed_roots: &[PathBuf],
    ) -> Result<(Vec<Action>, Vec<String>), String> {
        self.refuel(allowed_roots)?;
        let (ptr, len) = self.put(request.as_bytes())?;
        let f = self
            .instance
            .get_typed_func::<(i32, i32), i64>(&mut self.store, "on_command")
            .map_err(|_| "the plugin exports no `on_command(i32, i32) -> i64`".to_string())?;
        let packed = f.call(&mut self.store, (ptr, len)).map_err(why)?;
        let reply = self.take(packed)?;
        let mut reply: Reply = if reply.trim().is_empty() {
            Reply::default()
        } else {
            serde_json::from_str(&reply).map_err(|e| format!("bad reply from the plugin: {e}"))?
        };
        reply.actions.truncate(MAX_ACTIONS_PER_CALL);
        Ok((
            reply.actions,
            std::mem::take(&mut self.store.data_mut().logs),
        ))
    }

    /// Runs `on_columns` with a JSON request `{"column","paths":[…]}` and returns one text per
    /// path, in order. Each is cut to `MAX_CELL_CHARS`; a short or long reply is made to fit.
    pub fn columns(
        &mut self,
        request: &str,
        count: usize,
        allowed_roots: &[PathBuf],
    ) -> Result<Vec<String>, String> {
        self.refuel(allowed_roots)?;
        let (ptr, len) = self.put(request.as_bytes())?;
        let f = self
            .instance
            .get_typed_func::<(i32, i32), i64>(&mut self.store, "on_columns")
            .map_err(|_| "the plugin exports no `on_columns(i32, i32) -> i64`".to_string())?;
        let packed = f.call(&mut self.store, (ptr, len)).map_err(why)?;
        let reply = self.take(packed)?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Cells {
            #[serde(default)]
            values: Vec<String>,
        }
        let cells: Cells = if reply.trim().is_empty() {
            Cells { values: Vec::new() }
        } else {
            serde_json::from_str(&reply).map_err(|e| format!("bad reply from the plugin: {e}"))?
        };
        self.store.data_mut().logs.clear();
        let mut values: Vec<String> = cells
            .values
            .into_iter()
            .take(count)
            .map(|v| {
                v.chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_CELL_CHARS)
                    .collect()
            })
            .collect();
        values.resize(count, String::new());
        Ok(values)
    }

    /// Tells the plugin the theme (JSON). Plugins without `on_theme` simply ignore it.
    pub fn theme(&mut self, json: &str) -> Result<(), String> {
        let Ok(f) = self
            .instance
            .get_typed_func::<(i32, i32), ()>(&mut self.store, "on_theme")
        else {
            return Ok(());
        };
        self.refuel(&[])?;
        let (ptr, len) = self.put(json.as_bytes())?;
        f.call(&mut self.store, (ptr, len)).map_err(why)
    }

    fn take(&mut self, packed: i64) -> Result<String, String> {
        let (ptr, len) = (
            ((packed as u64) >> 32) as usize,
            (packed as u64 & 0xffff_ffff) as usize,
        );
        if len == 0 {
            return Ok(String::new());
        }
        if len > MAX_REPLY_BYTES {
            return Err(format!("reply larger than {} KiB", MAX_REPLY_BYTES >> 10));
        }
        let data = self.memory.data(&self.store);
        let bytes = data
            .get(ptr..ptr.checked_add(len).ok_or("bad reply pointer")?)
            .ok_or("the plugin's reply points outside its memory")?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "the plugin's reply is not UTF-8".to_string())
    }
}
