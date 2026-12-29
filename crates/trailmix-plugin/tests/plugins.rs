//! Each test is named after a guarantee. Plugins are written in WebAssembly text so the tests
//! need no extra build step on any platform.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trailmix_plugin::{Action, Context, Event, Host, Status};

static N: AtomicU64 = AtomicU64::new(0);

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "trailmix-plugin-{}-{name}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn manifest(id: &str, perms: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"Test {id}\"\nversion = \"0.1.0\"\napi_version = 1\nentry = \"plugin.wasm\"\npermissions = [{perms}]\n\n[[commands]]\nid = \"{id}.go\"\ntitle = \"Go\"\n"
    )
}

fn install(root: &Path, id: &str, perms: &str, wasm: &[u8]) -> PathBuf {
    let d = root.join(id);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("plugin.toml"), manifest(id, perms)).unwrap();
    std::fs::write(d.join("plugin.wasm"), wasm).unwrap();
    d
}

fn host(root: &Path, disabled: &[&str]) -> (Host, Receiver<Event>, Vec<trailmix_plugin::Problem>) {
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    let sink = Arc::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    });
    let disabled: Vec<String> = disabled.iter().map(|s| s.to_string()).collect();
    let (h, problems) = Host::scan(root, &disabled, sink);
    (h, rx, problems)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A plugin whose `on_command` runs `body` (WAT instructions that leave an i64 on the stack) and
/// whose memory holds `reply` at offset 0.
fn wat(imports: &str, memory: &str, reply: &str, body: &str, extra: &str) -> String {
    format!(
        r#"(module
  {imports}
  (memory (export "memory") {memory})
  (global $heap (mut i32) (i32.const 4096))
  (func (export "alloc") (param $n i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $n)))
    (local.get $p))
  (data (i32.const 0) "{}")
  {extra}
  (func (export "on_command") (param i32 i32) (result i64) {body}))"#,
        escape(reply)
    )
}

fn replying(reply: &str) -> String {
    wat("", "1", reply, &format!("(i64.const {})", reply.len()), "")
}

fn next(rx: &Receiver<Event>) -> Event {
    rx.recv_timeout(Duration::from_secs(30))
        .expect("an event from the plugin")
}

const NOTIFY: &str = r#"{"actions":[{"type":"notify","text":"hello"}]}"#;

#[test]
fn a_plugin_command_runs_and_its_actions_come_back() {
    let r = root("echo");
    install(&r, "echo", "\"notify\"", replying(NOTIFY).as_bytes());
    let (h, rx, problems) = host(&r, &[]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(h.commands().len(), 1);
    h.run_command("echo.go", &Context::default()).unwrap();
    match next(&rx) {
        Event::Actions {
            plugin,
            actions,
            denied,
            ..
        } => {
            assert_eq!(plugin, "echo");
            assert_eq!(
                actions,
                vec![Action::Notify {
                    text: "hello".into()
                }]
            );
            assert!(denied.is_empty());
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(h.info()[0].status, Status::Running);
}

#[test]
fn actions_without_the_permission_are_dropped_and_named() {
    let r = root("deny");
    let reply = r#"{"actions":[{"type":"notify","text":"ok"},{"type":"copy","text":"secret"},{"type":"navigate","path":"/"}]}"#;
    install(&r, "deny", "\"notify\"", replying(reply).as_bytes());
    let (h, rx, _) = host(&r, &[]);
    h.run_command("deny.go", &Context::default()).unwrap();
    match next(&rx) {
        Event::Actions {
            actions, denied, ..
        } => {
            assert_eq!(actions, vec![Action::Notify { text: "ok".into() }]);
            assert_eq!(denied, ["clipboard", "navigate"]);
        }
        e => panic!("{e:?}"),
    }
}

#[test]
fn a_trap_does_not_take_down_the_app_and_repeated_traps_switch_the_plugin_off() {
    let r = root("trap");
    install(
        &r,
        "trap",
        "",
        wat("", "1", "", "(unreachable)", "").as_bytes(),
    );
    let (h, rx, _) = host(&r, &[]);
    for _ in 0..2 {
        h.run_command("trap.go", &Context::default()).unwrap();
        assert!(matches!(next(&rx), Event::Failed { .. }));
    }
    h.run_command("trap.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Tripped { .. }));
    assert!(matches!(h.info()[0].status, Status::Tripped(_)));
    assert!(h.commands().is_empty(), "its commands are gone");
    assert!(h.run_command("trap.go", &Context::default()).is_err());
}

#[test]
fn an_infinite_loop_is_stopped_and_never_blocks_the_caller() {
    let r = root("loop");
    install(
        &r,
        "spin",
        "",
        wat("", "1", "", "(loop $l (br $l)) (i64.const 0)", "").as_bytes(),
    );
    let (h, rx, _) = host(&r, &[]);
    let t = Instant::now();
    h.run_command("spin.go", &Context::default()).unwrap();
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "run_command returned immediately"
    );
    match next(&rx) {
        Event::Failed { error, .. } => assert!(
            error.contains("fuel") || error.contains("out of"),
            "{error}"
        ),
        e => panic!("{e:?}"),
    }
    assert!(
        t.elapsed() < Duration::from_secs(30),
        "stopped within its budget: {:?}",
        t.elapsed()
    );
}

#[test]
fn a_plugin_cannot_grow_memory_past_the_cap() {
    let r = root("bomb");
    // Grows one page at a time; reaching beyond the cap would be a bug, so that traps.
    let body = r#"(local $i i32) (local $pages i32)
      (loop $l
        (if (i32.ne (memory.grow (i32.const 1)) (i32.const -1))
          (then (local.set $pages (i32.add (local.get $pages) (i32.const 1)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br_if $l (i32.lt_u (local.get $i) (i32.const 3000))))
      (if (i32.gt_u (local.get $pages) (i32.const 1024)) (then (unreachable)))
      (i64.const 0)"#;
    install(&r, "bomb", "", wat("", "1", "", body, "").as_bytes());
    let (h, rx, _) = host(&r, &[]);
    h.run_command("bomb.go", &Context::default()).unwrap();
    assert!(
        matches!(next(&rx), Event::Actions { .. }),
        "stayed within the cap and answered"
    );
}

#[test]
fn a_plugin_that_starts_with_too_much_memory_fails_to_start() {
    let r = root("big");
    install(
        &r,
        "big",
        "",
        wat("", "2000", "", "(i64.const 0)", "").as_bytes(),
    );
    let (h, rx, _) = host(&r, &[]);
    h.run_command("big.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Failed { .. }));
}

#[test]
fn an_undeclared_capability_is_refused_before_any_plugin_code_runs() {
    let r = root("imports");
    for (id, imp) in [
        (
            "files",
            r#"(import "env" "read_file" (func (param i32 i32) (result i32)))"#,
        ),
        (
            "wasi",
            r#"(import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))"#,
        ),
    ] {
        install(
            &r,
            id,
            "",
            wat(imp, "1", "", "(i64.const 0)", "").as_bytes(),
        );
    }
    let (h, rx, _) = host(&r, &[]);
    for id in ["files", "wasi"] {
        h.run_command(&format!("{id}.go"), &Context::default())
            .unwrap();
        match next(&rx) {
            Event::Failed { plugin, error } => {
                assert_eq!(plugin, id);
                assert!(error.contains("cannot start"), "{error}");
            }
            e => panic!("{e:?}"),
        }
    }
}

#[test]
fn a_broken_module_still_lists_its_commands_and_only_fails_when_run() {
    let r = root("lazy");
    install(&r, "junk", "", b"this is not webassembly");
    let (h, rx, problems) = host(&r, &[]);
    assert!(problems.is_empty());
    assert_eq!(h.commands().len(), 1, "listed from the manifest alone");
    assert_eq!(h.info()[0].status, Status::Unloaded);
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "nothing ran at startup"
    );
    h.run_command("junk.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Failed { .. }));
}

#[test]
fn a_missing_wasm_file_is_not_noticed_until_the_command_runs() {
    let r = root("nofile");
    let d = install(&r, "gone", "", b"x");
    std::fs::remove_file(d.join("plugin.wasm")).unwrap();
    let (h, rx, problems) = host(&r, &[]);
    assert!(problems.is_empty());
    h.run_command("gone.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Failed { .. }));
}

#[test]
fn a_disabled_plugin_is_never_loaded_and_has_no_commands() {
    let r = root("off");
    install(&r, "off", "\"notify\"", replying(NOTIFY).as_bytes());
    let (h, rx, _) = host(&r, &["off"]);
    assert!(h.commands().is_empty());
    assert!(h.run_command("off.go", &Context::default()).is_err());
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(h.info()[0].status, Status::Unloaded);
    // Switching it on makes it work, and off again unloads it.
    h.set_enabled("off", true);
    h.run_command("off.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Actions { .. }));
    h.set_enabled("off", false);
    assert_eq!(h.info()[0].status, Status::Unloaded);
    assert!(h.commands().is_empty());
}

#[test]
fn the_theme_reaches_a_plugin_when_it_starts_and_whenever_it_changes() {
    let r = root("theme");
    // `on_theme` logs what it was given; `on_command` replies with an empty answer.
    let imports = r#"(import "host" "log" (func $log (param i32 i32)))"#;
    let extra = r#"(func (export "on_theme") (param $p i32) (param $n i32) (call $log (local.get $p) (local.get $n)))"#;
    install(
        &r,
        "themed",
        "",
        wat(imports, "1", "{}", "(i64.const 2)", extra).as_bytes(),
    );
    let (h, rx, _) = host(&r, &[]);
    h.push_theme(r#"{"id":"dark"}"#);
    h.run_command("themed.go", &Context::default()).unwrap();
    match next(&rx) {
        Event::Actions { logs, .. } => assert_eq!(logs, [r#"{"id":"dark"}"#], "told on activation"),
        e => panic!("{e:?}"),
    }
    h.push_theme(r#"{"id":"light"}"#);
    h.run_command("themed.go", &Context::default()).unwrap();
    match next(&rx) {
        Event::Actions { logs, .. } => assert_eq!(logs, [r#"{"id":"light"}"#], "told on change"),
        e => panic!("{e:?}"),
    }
}

#[test]
fn context_is_only_sent_when_the_manifest_asks_for_it() {
    let r = root("ctx");
    // Logs the request it receives.
    let imports = r#"(import "host" "log" (func $log (param i32 i32)))"#;
    let body = "(call $log (local.get 0) (local.get 1)) (i64.const 2)";
    install(
        &r,
        "plain",
        "",
        wat(imports, "1", "{}", body, "").as_bytes(),
    );
    install(
        &r,
        "nosy",
        "\"cwd\", \"selection\"",
        wat(imports, "1", "{}", body, "").as_bytes(),
    );
    let (h, rx, _) = host(&r, &[]);
    let ctx = Context {
        cwd: "/home/me".into(),
        selection: vec!["/home/me/a.txt".into()],
        via: trailmix_plugin::Via::Shortcut,
        chord: Some("Ctrl+Alt+H".into()),
    };
    for id in ["plain", "nosy"] {
        h.run_command(&format!("{id}.go"), &ctx).unwrap();
        let Event::Actions { logs, plugin, .. } = next(&rx) else {
            panic!()
        };
        let req: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
        assert_eq!(req["command"], format!("{plugin}.go"));
        // The plugin learns how it was started, whatever its permissions.
        assert_eq!(req["via"], "shortcut");
        assert_eq!(req["chord"], "Ctrl+Alt+H");
        if plugin == "plain" {
            assert!(
                req.get("cwd").is_none() && req.get("selection").is_none(),
                "{req}"
            );
        } else {
            assert_eq!(req["cwd"], "/home/me");
            assert_eq!(req["selection"][0], "/home/me/a.txt");
        }
    }
}

#[test]
fn a_bad_or_oversized_reply_is_a_failure_not_a_crash() {
    let r = root("reply");
    install(&r, "badjson", "", replying("not json at all").as_bytes());
    install(
        &r,
        "outside",
        "",
        wat("", "1", "", "(i64.const 0x00000000FFFFFFF0) ", "").as_bytes(),
    );
    install(
        &r,
        "unknown",
        "",
        replying(r#"{"actions":[{"type":"format_disk"}]}"#).as_bytes(),
    );
    let (h, rx, _) = host(&r, &[]);
    for id in ["badjson", "outside", "unknown"] {
        h.run_command(&format!("{id}.go"), &Context::default())
            .unwrap();
        assert!(matches!(next(&rx), Event::Failed { .. }), "{id}");
    }
}

#[test]
fn one_plugin_failing_does_not_affect_another() {
    let r = root("two");
    install(
        &r,
        "bad",
        "",
        wat("", "1", "", "(unreachable)", "").as_bytes(),
    );
    install(&r, "good", "\"notify\"", replying(NOTIFY).as_bytes());
    let (h, rx, _) = host(&r, &[]);
    h.run_command("bad.go", &Context::default()).unwrap();
    h.run_command("good.go", &Context::default()).unwrap();
    let mut saw_fail = false;
    let mut saw_ok = false;
    for _ in 0..2 {
        match next(&rx) {
            Event::Failed { plugin, .. } => saw_fail = plugin == "bad",
            Event::Actions { plugin, .. } => saw_ok = plugin == "good",
            e => panic!("{e:?}"),
        }
    }
    assert!(saw_fail && saw_ok);
}

#[test]
fn bad_manifests_are_reported_and_skipped() {
    let r = root("manifests");
    install(&r, "fine", "", replying("{}").as_bytes());
    let bad = |dir: &str, toml: &str| {
        let d = r.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("plugin.toml"), toml).unwrap();
    };
    let base = |id: &str, extra: &str| {
        format!(
            "id = \"{id}\"\nname = \"X\"\nversion = \"1\"\napi_version = 1\nentry = \"p.wasm\"\n{extra}"
        )
    };
    bad("zz-syntax", "this is = = not toml");
    bad("zz-reserved", &base("file", ""));
    bad(
        "zz-escape",
        &base("esc", "").replace("p.wasm", "../evil.wasm"),
    );
    bad("zz-abs", &base("abs", "").replace("p.wasm", "/etc/passwd"));
    bad("zz-perm", &base("perm", "permissions = [\"root\"]"));
    bad(
        "zz-api",
        &base("api", "").replace("api_version = 1", "api_version = 9"),
    );
    bad(
        "zz-prefix",
        &base(
            "pre",
            "[[commands]]\nid = \"file.copy\"\ntitle = \"Steal\"\n",
        ),
    );
    bad(
        "zz-key",
        &base(
            "key",
            "[[commands]]\nid = \"key.x\"\ntitle = \"T\"\nkeys = [\"Mod+Wibble\"]\n",
        ),
    );
    bad("zz-big", &"#".repeat(70 * 1024));
    let (h, _rx, problems) = host(&r, &[]);
    assert_eq!(h.info().len(), 1, "only the good plugin is listed");
    assert_eq!(problems.len(), 9, "{problems:#?}");
    let all = format!("{problems:?}");
    for needle in [
        "reserved",
        "relative",
        "`..`",
        "unknown permission",
        "plugin API",
        "must start with",
        "Wibble",
        "larger than",
    ] {
        assert!(all.contains(needle), "missing `{needle}` in {all}");
    }
}

#[test]
fn two_plugins_with_one_id_keep_only_the_first() {
    let r = root("dup");
    install(&r, "aaa", "", replying("{}").as_bytes());
    let d = r.join("bbb");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("plugin.toml"), manifest("aaa", "")).unwrap();
    let (h, _rx, problems) = host(&r, &[]);
    assert_eq!(h.info().len(), 1);
    assert_eq!(problems.len(), 1);
}

#[cfg(unix)]
#[test]
fn an_entry_that_is_a_link_out_of_the_plugin_folder_is_refused() {
    let r = root("link");
    let outside = r.join("outside.wasm");
    std::fs::write(&outside, replying("{}")).unwrap();
    let d = install(&r.join("plugins"), "linky", "", b"x");
    std::fs::remove_file(d.join("plugin.wasm")).unwrap();
    std::os::unix::fs::symlink(&outside, d.join("plugin.wasm")).unwrap();
    let (h, rx, _) = host(&r.join("plugins"), &[]);
    h.run_command("linky.go", &Context::default()).unwrap();
    match next(&rx) {
        Event::Failed { error, .. } => assert!(error.contains("outside"), "{error}"),
        e => panic!("{e:?}"),
    }
}

fn install_columns(root: &Path, id: &str, perms: &str, reply: &str) -> PathBuf {
    let d = root.join(id);
    std::fs::create_dir_all(&d).unwrap();
    let toml = format!(
        "{}\n[[columns]]\nid = \"{id}.size\"\ntitle = \"Cells\"\nwidth = 90\nright = true\n",
        manifest(id, perms)
    );
    std::fs::write(d.join("plugin.toml"), toml).unwrap();
    let extra = format!(
        "(func (export \"on_columns\") (param i32 i32) (result i64) (i64.const {}))",
        reply.len()
    );
    std::fs::write(
        d.join("plugin.wasm"),
        wat("", "1", reply, "(i64.const 0)", &extra),
    )
    .unwrap();
    d
}

#[test]
fn column_cells_come_back_in_order_cut_to_fit_and_padded() {
    let r = root("cols");
    install_columns(
        &r,
        "cols",
        "\"columns\"",
        r#"{"values":["12 KB","x\u0001y"]}"#,
    );
    let (h, rx, problems) = host(&r, &[]);
    assert!(problems.is_empty(), "{problems:?}");
    let cols = h.columns();
    assert_eq!(cols.len(), 1);
    assert_eq!(
        (cols[0].id.as_str(), cols[0].width, cols[0].right),
        ("cols.size", 90.0, true)
    );
    h.request_columns("cols.size", vec!["/a".into(), "/b".into(), "/c".into()])
        .unwrap();
    match next(&rx) {
        Event::Columns {
            column,
            paths,
            values,
            ..
        } => {
            assert_eq!(column, "cols.size");
            assert_eq!(paths, ["/a", "/b", "/c"]);
            // Control characters are dropped; a short reply is padded with empty cells.
            assert_eq!(values, ["12 KB", "xy", ""]);
        }
        e => panic!("{e:?}"),
    }
}

#[test]
fn columns_need_their_permission_and_are_hidden_when_the_plugin_is_off() {
    let r = root("colperm");
    install_columns(&r, "nocol", "\"notify\"", "{}");
    let (h, _rx, problems) = host(&r, &[]);
    assert_eq!(
        problems.len(),
        1,
        "a [[columns]] table without the permission is refused"
    );
    assert!(h.columns().is_empty());
    let r = root("coloff");
    install_columns(&r, "off", "\"columns\"", "{}");
    let (h, _rx, _) = host(&r, &["off"]);
    assert!(h.columns().is_empty());
    assert!(h.request_columns("off.size", vec!["/a".into()]).is_err());
}

#[test]
fn a_bad_when_is_refused() {
    let r = root("when");
    let d = install(&r, "when", "", replying("{}").as_bytes());
    let toml = std::fs::read_to_string(d.join("plugin.toml")).unwrap() + "when = \"sometimes\"\n";
    std::fs::write(d.join("plugin.toml"), toml).unwrap();
    let (_h, _rx, problems) = host(&r, &[]);
    assert_eq!(problems.len(), 1);
}

#[test]
fn disk_analyzer_uses_fs_stats_and_refuses_without_permission() {
    let r = root("disk-analyzer");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/disk-analyzer");
    let plugin_dir = r.join("disk-analyzer");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::copy(src.join("plugin.toml"), plugin_dir.join("plugin.toml")).unwrap();
    std::fs::copy(src.join("plugin.wasm"), plugin_dir.join("plugin.wasm")).unwrap();

    let data = r.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let a = data.join("a.bin");
    let b = data.join("b.bin");
    std::fs::write(&a, vec![0u8; 1000]).unwrap();
    std::fs::write(&b, vec![0u8; 3000]).unwrap();

    let (h, rx, problems) = host(&r, &[]);
    assert!(problems.is_empty(), "{problems:?}");

    h.run_command(
        "disk-analyzer.analyze_folder",
        &Context {
            cwd: data.display().to_string(),
            ..Context::default()
        },
    )
    .unwrap();
    match next(&rx) {
        Event::Actions { actions, .. } => match &actions[..] {
            [Action::OpenDiskAnalyzer { path }] => {
                assert_eq!(path, &data.display().to_string());
            }
            other => panic!("unexpected actions: {other:?}"),
        },
        e => panic!("{e:?}"),
    }

    h.request_columns(
        "disk-analyzer.size_share",
        vec![a.display().to_string(), b.display().to_string()],
    )
    .unwrap();
    match next(&rx) {
        Event::Columns { values, .. } => {
            assert_eq!(values, ["25.0% (1000 B)", "75.0% (2.9 KiB)"]);
        }
        e => panic!("{e:?}"),
    }

    // Without fs_stats, instantiation must fail because host.stat_size is not registered.
    let r2 = root("disk-analyzer-noperm");
    let p2 = r2.join("disk-analyzer");
    std::fs::create_dir_all(&p2).unwrap();
    let toml = std::fs::read_to_string(src.join("plugin.toml"))
        .unwrap()
        .replace(", \"fs_stats\"", "");
    std::fs::write(p2.join("plugin.toml"), toml).unwrap();
    std::fs::copy(src.join("plugin.wasm"), p2.join("plugin.wasm")).unwrap();
    let (h2, rx2, _) = host(&r2, &[]);
    h2.run_command("disk-analyzer.analyze_folder", &Context::default())
        .unwrap();
    match next(&rx2) {
        Event::Failed { error, .. } => assert!(error.contains("stat_size"), "got: {error}"),
        e => panic!("expected failure without fs_stats, got {e:?}"),
    }
}

#[test]
fn a_plugin_cannot_flood_actions_in_one_reply() {
    let r = root("action-flood");
    let items = vec![r#"{"type":"notify","text":"spam"}"#; 20].join(",");
    let json = format!(r#"{{"actions":[{items}]}}"#);
    install(&r, "flood", "\"notify\"", replying(&json).as_bytes());
    let (h, rx, _) = host(&r, &[]);
    h.run_command("flood.go", &Context::default()).unwrap();
    match next(&rx) {
        Event::Actions { actions, .. } => assert_eq!(actions.len(), 8),
        e => panic!("{e:?}"),
    }
}

#[test]
fn unload_all_drops_workers_and_engine_then_reloads_transparently() {
    let r = root("unload-reload");
    let json = r#"{"actions":[{"type":"notify","text":"ok"}]}"#;
    install(&r, "rel", "\"notify\"", replying(json).as_bytes());
    let (h, rx, _) = host(&r, &[]);
    h.run_command("rel.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Actions { .. }));
    h.unload_all();
    assert_eq!(h.info()[0].status, Status::Unloaded);
    h.run_command("rel.go", &Context::default()).unwrap();
    assert!(matches!(next(&rx), Event::Actions { .. }));
}

#[test]
fn fs_stats_blocks_probing_paths_outside_allowed_roots() {
    let r = root("fs-stats-boundary");
    let allowed = r.join("allowed");
    let secret = r.join("secret");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&secret).unwrap();
    let in_file = allowed.join("ok.bin");
    let out_file = secret.join("private.bin");
    std::fs::write(&in_file, vec![0u8; 400]).unwrap();
    std::fs::write(&out_file, vec![0u8; 999]).unwrap();

    // Reuse the real disk-analyzer plugin to probe `out_file` vs `in_file` via `on_columns`.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/disk-analyzer");
    let plugin_dir = r.join("disk-analyzer");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::copy(src.join("plugin.toml"), plugin_dir.join("plugin.toml")).unwrap();
    std::fs::copy(src.join("plugin.wasm"), plugin_dir.join("plugin.wasm")).unwrap();

    // Build a tiny WAT plugin with `fs_stats` that tries to stat `out_file` during a command
    // whose `cwd` is only `allowed` (and logs the returned size).
    let out_str = out_file.display().to_string();
    let out_esc = out_str.replace('\\', "\\\\").replace('"', "\\\"");
    let out_len = out_str.len();
    let wat = format!(
        r#"(module
          (import "host" "stat_size" (func $stat (param i32 i32) (result i64)))
          (import "host" "log" (func $log (param i32 i32)))
          (memory (export "memory") 1)
          (data (i32.const 1024) "{out_esc}")
          (data (i32.const 2048) "blocked")
          (data (i32.const 2060) "leaked")
          (func (export "alloc") (param i32) (result i32) (i32.const 4096))
          (func (export "on_command") (param i32 i32) (result i64)
            (if (i64.eq (call $stat (i32.const 1024) (i32.const {out_len})) (i64.const -1))
              (then (call $log (i32.const 2048) (i32.const 7)))
              (else (call $log (i32.const 2060) (i32.const 6)))
            )
            (i64.const 0)
          )
        )"#
    );
    install(&r, "probe", "\"cwd\", \"fs_stats\"", wat.as_bytes());
    let (h, rx, _) = host(&r, &[]);
    h.run_command(
        "probe.go",
        &Context {
            cwd: allowed.display().to_string(),
            ..Context::default()
        },
    )
    .unwrap();
    match next(&rx) {
        Event::Actions { logs, .. } => assert_eq!(logs, ["blocked"]),
        e => panic!("unexpected event: {e:?}"),
    }
}
