# Installing Trailmix (Windows)

1. Open the repository's **Releases** page and pick the newest release.
2. Download `Trailmix-Setup-<version>.exe` and double-click it. No administrator rights are needed.
3. Follow the wizard. Trailmix appears in the Start menu, and `tm` is added to your PATH.

Prefer no installer? Download `Trailmix-<version>-portable-windows-x64.zip`, unzip it anywhere and run `trailmix.exe`.

The `.iss` file under `installer/` is only the build script CI uses to make the installer; you never need to open it.

## Updates

Trailmix checks GitHub Releases a few seconds after it starts. When a newer build exists, an "Update to … available · Install" button appears in the status bar. Clicking it downloads the installer, checks it against the SHA-256 published with the release, and runs it silently; Trailmix closes and restarts itself.

Settings → "Check for updates" turns the automatic check off, "Include test builds" limits it to tagged releases, and the command palette has "Check for updates". Updating in place works for installs made with the installer; the portable zip should be replaced by hand.
