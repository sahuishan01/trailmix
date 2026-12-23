# Writing a Trailmix plugin

A plugin is a folder in `<config dir>/trailmix/plugins/` (Linux `~/.config`, Windows `%APPDATA%`)
with two files: `plugin.toml` and a WebAssembly module. `plugins/hello` is a complete example
in Rust (about 1.5 KB of wasm, no dependencies).

## plugin.toml

```toml
id = "hello"              # a-z 0-9 -, unique; built-in names like "file" are reserved
name = "Hello"
version = "0.1.0"
api_version = 1
entry = "plugin.wasm"     # relative to this folder
permissions = ["notify", "clipboard", "cwd"]

[[commands]]
id = "hello.greet"        # must start with "<id>."
title = "Hello: greet"
keys = ["Mod+Alt+H"]      # optional; users can rebind it in Settings
when = "selection"        # optional: only run from a shortcut when something is selected
                          # ("selection", "file" or "folder"); otherwise the key is left to the app
menu = "file"             # optional: also in the right-click menu for a "file", "folder",
                          # "any" (file or folder) or empty space ("background")
```

| permission  | lets the plugin…                                   |
|-------------|----------------------------------------------------|
| `notify`    | show a message in the status bar                   |
| `clipboard` | put text on the clipboard                          |
| `navigate`  | ask the app to open a folder                       |
| `cwd`       | be told the open folder's path                     |
| `selection` | be told the paths of the selected items            |
| `columns`   | fill list columns (it is told the paths shown)     |
| `fs_stats`  | read file and folder sizes (no file contents)      |

## Columns

```toml
permissions = ["columns"]

[[columns]]
id = "hello.length"       # must start with "<id>."
title = "Length"          # up to 24 characters
width = 90                # optional, 48-400 points
right = true              # optional: right-align
```

Columns are off until the user switches them on in Settings → Plugins. The app only asks about
rows on screen (and a few around them), at most 200 paths per call, never twice for an unchanged
file, and never waits for the answer. If the user scrolls on, a request that has not started is
replaced by the newer one.

## Shortcuts

A command's `keys` are looked up by the app. The request tells the plugin how it was started:
`"via": "shortcut" | "palette" | "menu"` and, for shortcuts, `"chord": "Ctrl+Alt+H"`. With `when`
set, a shortcut that cannot apply (nothing selected, wrong kind) is not given to the plugin at
all: the key passes on to the app, so a plugin can share a chord with ordinary typing without
stealing it. The palette and menu explain what to select instead.

## The module

Core WebAssembly (`wasm32-unknown-unknown`, no WASI). Exports:

* `memory`
* `alloc(len: i32) -> i32` — room for a message from the app
* `on_command(ptr: i32, len: i32) -> i64` — gets `{"api":1,"command":"hello.greet","cwd":"…"}`
  and returns `(reply_ptr << 32) | reply_len`, a JSON reply such as
  `{"actions":[{"type":"notify","text":"Hi"},{"type":"copy","text":"…"},{"type":"navigate","path":"/tmp"}]}`
  (0 = no reply)
* `on_columns(ptr: i32, len: i32) -> i64` — only for plugins with columns; gets
  `{"api":1,"column":"hello.length","paths":["…","…"]}` and returns
  `{"values":["12","7"]}`, one text per path in the same order (cut to 80 characters)
* `on_theme(ptr: i32, len: i32)` — optional; gets the theme (`{"id","name","dark","tokens":{…}}`)
  when the plugin starts and whenever the theme changes

The imports are `host.log(ptr: i32, len: i32)` and, when the plugin declares the `fs_stats`
permission, `host.stat_size(ptr: i32, len: i32) -> i64` (returns the byte size of a file or
bounded directory walk, skipping symlinks, or `-1` on error). A module that imports anything else
is refused before it runs.

## What the app guarantees

* Nothing of a plugin is read or run until its first command; disabled plugins are never loaded.
* Actions without the matching permission are dropped and the user is told.
* A call gets a fixed amount of CPU (an endless loop is stopped) and at most 64 MiB of memory.
* A crash drops that instance only; the next command starts a fresh one. Three failures switch
  the plugin off until restart. The app itself never waits for a plugin.

Build the example: `cd plugins/hello && cargo build --release --target wasm32-unknown-unknown`,
then copy `target/wasm32-unknown-unknown/release/hello_plugin.wasm` to `plugin.wasm`.

## Sharing and installing

Settings → Plugins → **Share** packs the plugin folder into `<id>-<version>.tmplugin` (a zip) in
the folder you have open. To install one, select the file and run **Install plugin from the
selected file** from the palette. The app unpacks it into a staging folder, reads `plugin.toml`,
checks that the module exists and is under 16 MiB, then asks you, listing in plain words what its
permissions allow. Nothing runs before you say yes; "No" removes the staged files. Installing over
an existing plugin with the same id replaces it.
