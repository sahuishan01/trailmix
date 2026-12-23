# Disk & Space Analyzer (Trailmix Plugin)

A standalone-ready Trailmix plugin scaffold for disk and space analysis, built in `no_std` Rust for `wasm32-unknown-unknown` with zero external dependencies.

> **Status:** Uses Trailmix's `fs_stats` permission (`host.stat_size`) to measure real file and folder sizes without reading file contents.

## Commands & Columns

- **Disk Analyzer: analyze current folder** (`disk-analyzer.analyze_folder`, `Mod+Alt+D`, background context menu)
- **Disk Analyzer: analyze selected items** (`disk-analyzer.analyze_selection`, requires selection, file/folder context menu)
- **Space Share** column (`disk-analyzer.size_share`, right-aligned, shows each item's percentage share and formatted size)

## Build Locally

```sh
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/disk_analyzer_plugin.wasm plugin.wasm
```

On PowerShell:

```powershell
cargo build --release --target wasm32-unknown-unknown
Copy-Item target\wasm32-unknown-unknown\release\disk_analyzer_plugin.wasm plugin.wasm -Force
```

## Package `.tmplugin`

```sh
zip -j disk-analyzer.tmplugin plugin.toml plugin.wasm
```

Pushing a `v*` tag runs `.github/workflows/release.yml` to build and publish `disk-analyzer.tmplugin` as a GitHub Release asset.
