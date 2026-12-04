# Trailmix

A fast, native, plugin-friendly file manager written in Rust on the [Rune](https://github.com/anomalyco/rune) GUI framework.
CLI: `trailmix`, with the short alias `tm` (quick helpers come later).

Status: explorer with file operations, undo, local-time dates and live folder updates.

```bash
cargo run -p trailmix-app                 # open the window
cargo run -p trailmix-app -- --snap out.png --scene light   # headless screenshot
cargo test --workspace
```

Linux build needs `libxkbcommon-dev libwayland-dev`; headless screenshots in a container need `mesa-vulkan-drivers`.
Rune is pinned to one `dev` rev in `Cargo.toml`; bump it together with the whole `[patch.crates-io]` list.
