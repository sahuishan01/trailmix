# Trailmix Web Browser Plugin

Independent, installable WebAssembly plugin (`plugins/web`) that uses Trailmix's host-managed,
OS-native WebView capability (`trailmix-webview`):

- **Windows**: Microsoft Edge WebView2 (`ICoreWebView2`)
- **macOS**: `WKWebView`
- **Linux**: `WebKitGTK`

No Chromium/CEF binaries are bundled, and the plugin itself runs inside Trailmix's zero-WASI
WASM sandbox with only the `webview` and `notify` permissions.

## Build & Package (`.tmplugin`)

```bash
rustup target add wasm32-unknown-unknown
cargo build --manifest-path plugins/web/Cargo.toml --release --target wasm32-unknown-unknown
cp plugins/web/target/wasm32-unknown-unknown/release/web_plugin.wasm plugin.wasm
zip -j web.tmplugin plugins/web/plugin.toml plugin.wasm
```

## Install in Trailmix

1. Select `web.tmplugin` in Trailmix.
2. Open the Command Palette (`Ctrl+Shift+P`) and run **Install plugin from the selected file**.
3. Use `Ctrl+Alt+W` (**Web: open browser**) or **Web: close browser**.
