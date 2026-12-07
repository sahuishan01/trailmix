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

## The module

Core WebAssembly (`wasm32-unknown-unknown`, no WASI). Exports:

* `memory`
* `alloc(len: i32) -> i32` — room for a message from the app
* `on_command(ptr: i32, len: i32) -> i64` — gets `{"api":1,"command":"hello.greet","cwd":"…"}`
  and returns `(reply_ptr << 32) | reply_len`, a JSON reply such as
  `{"actions":[{"type":"notify","text":"Hi"},{"type":"copy","text":"…"},{"type":"navigate","path":"/tmp"}]}`
  (0 = no reply)
* `on_theme(ptr: i32, len: i32)` — optional; gets the theme (`{"id","name","dark","tokens":{…}}`)
  when the plugin starts and whenever the theme changes

The only import is `host.log(ptr: i32, len: i32)`. A module that imports anything else is
refused before it runs.

## What the app guarantees

* Nothing of a plugin is read or run until its first command; disabled plugins are never loaded.
* Actions without the matching permission are dropped and the user is told.
* A call gets a fixed amount of CPU (an endless loop is stopped) and at most 64 MiB of memory.
* A crash drops that instance only; the next command starts a fresh one. Three failures switch
  the plugin off until restart. The app itself never waits for a plugin.

Build the example: `cd plugins/hello && cargo build --release --target wasm32-unknown-unknown`,
then copy `target/wasm32-unknown-unknown/release/hello_plugin.wasm` to `plugin.wasm`.
