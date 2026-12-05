# Trailmix plan

Principles: UI-free crates are testable without Rune; a plugin can never take the app down; nothing is granted by default.

## Crates
- `trailmix-theme`: serializable design tokens, built-in themes, validation. (done)
- `trailmix-settings`: versioned TOML, atomic save, corrupt-file recovery. (done)
- `trailmix-app`: Rune UI. (skeleton done)
- `trailmix-core` (next): listing, path validation, file operations, no UI types.
- `trailmix-keymap`: rebindable shortcuts, conflict detection, command palette registry.
- `trailmix-plugin-api`: WIT interface + guest SDK (declarative widget tree, theme tokens, capabilities).
- `trailmix-plugin-host`: wasmtime component host.

## Plugin design (chosen: WASM components in wasmtime)
Why: in-process speed with hard isolation; a trap is catchable and cannot touch host memory.
- Per-plugin memory cap and fuel/epoch limits; a trap or timeout marks the plugin crashed, the app continues.
- Capabilities declared in `manifest.toml`, granted by the user, none by default; fs access only via preopened dirs.
- Lazy loading: startup parses manifests only; a plugin is compiled and instantiated on first use (view-rail click, command, settings page). Compiled modules are cached.
- Theme passing: the host sends the token struct on activation and on every theme change.
- Plugin UI: a small declarative widget tree (text, button, list, input, stack) rendered by the host with the current theme.

## Milestones
1. Window + theme switch + settings persistence. (done)
2. Explorer: streamed listing, tabs, history, selection, sort, clickable breadcrumb, virtualized table, copy/cut/paste, rename, new folder, trash, undo, conflict prompts, progress and cancel. (done) Live folder updates and OS-time-zone dates are in. Next: context menu, open-with-default-app, search.
3. Keymap + command palette + settings UI.
4. Plugin host + example plugin; tests that a panicking or looping plugin leaves the app running.
5. Remaining features: dual pane, preview, bulk rename, duplicates, metrics bar, `tm` CLI.

## Plugin system (v1)

**Goal:** plugins can add commands (palette, shortcuts) and react to the theme, and a broken or
hostile plugin can never take the app down or freeze it.

- **Crate `trailmix-plugin`** is the only crate that depends on wasmtime.
- **Startup reads manifests only.** `<config dir>/trailmix/plugins/*/plugin.toml` (size-capped):
  id, name, version, `api_version`, `entry` (relative, no `..`, must stay inside the plugin
  folder after symlinks resolve), `permissions`, `[[commands]]`. Command ids must start with
  `<plugin-id>.` and plugin ids cannot use a built-in namespace, so plugins cannot shadow
  built-ins. A bad manifest is reported in Settings and skipped; it is never fatal.
- **Lazy loading.** The wasm file is not read, compiled or instantiated, and no thread exists,
  until the plugin's first command. Disabled plugins never load.
- **ABI v1: core WebAssembly + JSON.** Exports `memory`, `alloc(len)`, `on_command(ptr,len) -> i64`
  (packed ptr/len of a JSON reply), optional `on_theme(ptr,len)`. The only import is
  `host.log`. Plugins return *actions* (`notify`, `copy`, `navigate`); the host checks each
  against the manifest's permissions and drops the rest. Context (`cwd`, `selection`) is only
  sent if the permission is declared. No WASI: no files, network or environment.
  Any language that compiles to a plain wasm module works (Rust, C/C++, Zig, AssemblyScript, Go
  via TinyGo).
- **Isolation.** One store and one worker thread per plugin; results come back through the
  app's message channel so the UI never waits. Fuel caps CPU per call, store limits cap memory.
  A trap drops that instance (the next command starts a fresh one); three crashes disable the
  plugin for the session.
- **Theme.** The current theme (JSON) is pushed when a plugin first activates and on every
  theme change.
- **Not in v1:** plugin-drawn panels (a declarative widget tree drawn by the host in the app's
  theme), file-system access through host calls, background tasks, a plugin store.
