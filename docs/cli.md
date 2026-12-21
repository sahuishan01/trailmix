# `tm`, Trailmix from a terminal

```text
tm              open the current folder
tm <path>...    open each folder (a file opens its folder with the file selected)
tm --help       help
```

If Trailmix is already running, each path opens as a **new tab in that window**; otherwise
`tm` starts the app on the first path (detached, so the terminal is free straight away).

## Install

`tm` is built together with the app:

```bash
cargo build --release -p trailmix-app -p trailmix-cli
```

Put `target/release/` (holding `tm` and `trailmix`) on your `PATH`, or copy both files to a folder
that is. `tm` looks for `trailmix` next to itself first, then on `PATH`.

## How it finds the running window

The app listens on a loopback-only TCP port and writes `port token` to `instance` in its config
folder (`~/.config/trailmix/` on Linux/macOS, `%APPDATA%\trailmix\` on Windows; mode `0600` on Unix).
`tm` reads that file and sends the token plus the path. A wrong token is ignored, only
`127.0.0.1` peers are accepted, a message is at most 4 KiB, and the only thing a message can do is
*show a folder*: nothing is ever executed. The file is removed when the app exits.
