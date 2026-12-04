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
