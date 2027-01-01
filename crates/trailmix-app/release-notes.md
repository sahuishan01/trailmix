## Build 50 — Security, stability & session fixes
- **Safer WebView & plugin storage.** Moved WebView2 browsing data out of `plugins/web` into `<config>/webview-data` so updating the Web plugin preserves logins/cookies and sharing it never packs private browser data. Fixed `web_active` index shifting when closing inactive WebView tabs.
- **Safer file operations, trash undo & archives.** Fixed `restore_many` so multi-file trash undo always restores the newest version in `O(M)` time; cleared Windows `readonly` attributes during cross-device moves and failed-copy rollbacks; truncated pre-allocated destination files if the source shrinks mid-copy; avoided double tree walks on same-device moves; blocked Windows reserved device names (`CON`, `NUL`, `LPT1`, `:`) in archive extraction and fixed solid RAR extraction when skipping links/unsafe entries; blocked `smb://./` device paths in the address bar; stopped content search from following symlinks/FIFOs.
- **UI, session & shortcut fixes.** Blocked `Delete`/arrow keys from leaking behind the Properties modal; fixed session restore when tab 0 vanished and preserved single-tab pins; kept colour tags synced on Undo/Redo of renames and moves; fixed `ContextMenu` shortcut round-tripping; fixed disabling Windows blur/acrylic (`set_accent(None)`); switched Performance HUD RAM to private memory (`PrivateUsage`); throttled archive compress/extract progress updates.

## Build 49 — Unbuffered pipelined copy with real-time progress
- **FastCopy-style unbuffered ring-buffer copier.** Large Windows file copies (`>= 4 MiB`) now use a 2-thread Reader/Writer pipeline with `8 × 1 MiB` 4 KiB-aligned buffers and `FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN`, eliminating both the OS page-cache sawtooth stalls and the frozen progress bar from `CopyFileExW` — delivering sustained flat disk throughput, live ~25 Hz progress updates, and instant mid-file cancellation.

## Build 48 — Faster, smoother file copy & move transfers
- **Hybrid high-throughput copy engine.** Large file copies on Windows (`>= 4 MiB`) now use native `CopyFileExW` with `COPY_FILE_NO_BUFFERING` to bypass OS page-cache flush stalls (eliminating the sawtooth speed drops on external USB drives). Medium files (`>= 2 MiB`) and non-Windows platforms use a 2-thread producer–consumer ring-buffer pipeline (`4 × 2 MiB`) so reads and writes overlap in parallel, while small files reuse a single buffer with sequential-scan hints and destination pre-allocation.
- **Throttled transfer progress updates.** Paste/move progress notifications are now throttled to ~30 Hz instead of firing on every 256 KiB chunk, keeping the UI responsive during high-speed transfers and large multi-file copies.

## Build 47 — Lower startup RAM, security hardening & reliability fixes
- **Automatic post-startup memory trim.** Trailmix now performs a one-time OS working-set trim ~3 seconds after startup settles (both on normal launches and on first open from `--background`), shedding cold initialization pages so fresh launches settle at ~30–40 MB RAM instead of staying around ~160 MB until minimized to tray.
- **Safer keyboard & focus handling.** Pressing `Delete`, `Enter`, `Space`, or arrow keys inside Disk Analyzer, Plugin UI, Duplicate Finder, Bulk Rename, Theme Editor, or What's New no longer leaks through to the hidden Files tab. `Space` Quick Look now works reliably after type-ahead expires, and `Ctrl+A` / `Ctrl+Click` keep right-click focus on the item you clicked.
- **Disk Analyzer stability, scale & RAM.** Fixed rescan + delete race conditions, removed an unused duplicate path index (saving ~150–250 MB on large drive scans), virtualized the tree list (removing the silent 500-row cutoff), and resumed cleared Disk Analyzer tabs cleanly after waking from the tray.
- **File Watcher & Space Share fixes.** Live file-change notices now ignore unrelated parent-folder sibling events, debounce bursts, and stop ignoring user folders named `Windows` or `Recovery`. Fixed `Space Share` column stranding on fast scroll, per-folder percentage calculation, and split-view column/rename/folder-size syncing.
- **Security & performance.** Enforced `fs_stats` path boundaries for WASM plugins, added `<iframe>` URL policy enforcement in WebView2, blocked decompression bombs / `.rar` packages / `..` URL traversal in plugin installs, prevented symlink overwrite and case-differing self-paste deletion in file operations, and sped up Bulk Rename, Grid view, session saving, and the Performance HUD.

## Build 46 — Unified tab bar for Disk Analyzer & plugins
- **One clean tab bar.** Disk Analyzer tabs (`DA: <folder> ×`) and plugin UI panes now appear right inside the main tab strip alongside your folder tabs (in both horizontal and vertical tab bar layouts) instead of duplicating as separate chips on the right. Clicking a folder tab switches straight back to **Files**.

## Build 45 — Multiple Disk Analyzer tabs
- **Open multiple Disk Analyzer tabs.** Analyzing different folders now opens each in its own dedicated tab chip (`DA: <folder> ×`) so you can scan and compare folders side by side without replacing the previous scan. Analyzing an already-open root folder switches straight to its tab, and closing one tab keeps the others open.

## Build 44 — Customizable global open hotkey
- **Change the global open hotkey in Settings.** Go to **Settings → Startup & Background → Global open hotkey** to record any `Ctrl`/`Alt`/`Shift` shortcut (default `Ctrl+Alt+E`), reset to default, or clear it to turn off — handy whenever another app or Windows Explorer already holds `Ctrl+Alt+E`. Registration errors now show right under the setting as well.

## Build 43 — Instant native Ctrl+Alt+E global hotkey
- **Reliable `Ctrl+Alt+E` hotkey.** Switched from the flaky Windows Start Menu shortcut hotkey to a native Win32 `RegisterHotKey`, so `Ctrl+Alt+E` opens or raises Trailmix instantly whenever it is running — minimized, behind other apps, or hidden in the background tray (and works for portable/dev builds too). Pair with **Start on login** + **Start hidden in tray** so it's always ready.

## Build 42 — Live drive space refresh & system-file watch filter
- **Auto-refreshing drive sizes.** Drive free space in the sidebar now refreshes automatically every 10 seconds while focused, after file operations finish, after Disk Analyzer deletes, on directory changes (debounced), and on **Refresh** (`Ctrl+R` / `F5`).
- **Manual drive refresh button.** Added a `↻` button beside the **DRIVES** heading in the sidebar to refresh drives and free space immediately.
- **Ignore Windows system files while watching.** Filtered OS/system paths (`Windows`, `$Recycle.Bin`, `System Volume Information`, `pagefile.sys`, `hiberfil.sys`, `NTUSER.DAT*`, `desktop.ini`, `Thumbs.db`, etc.) out of live folder watching so background OS churn never triggers spurious refreshes.
- **File Watcher & change notifications.** Added a **File Watcher** section in Settings with rate-limited status notices for non-system file changes in open tabs and user-chosen recursive watch folders (`Desktop`, `Documents`, `Downloads`, or the current folder), excluding dev/cache/temp noise (`node_modules`, `.git`, `target`, `*.tmp`, `*.crdownload`, etc.), plus a clickable **Recent activity** log.

## Build 41 — Right-click fix, cleaner top bar & organized Settings
- **Keep selection on right-click.** Left-clicking a file or folder and then right-clicking the same spot (including the blank space to the right of its name) now keeps it selected and opens its context menu; right-clicking an unselected blank area still clears selection and opens the folder menu.
- **Cleaner top bar.** Removed the **Select** toggle button — use **Ctrl** / **Cmd** and **Shift** clicks for multi-selection.
- **Organized Settings.** Split Settings into clear cards (**Appearance**, **Files & Layout**, **Tab Bar**, **Recents**, **Startup & Background**, **Web Browser**, **Performance HUD**, **Plugins**, **Shortcuts**, and **Updates & About**) with a left-hand section sidebar and live search across all sections.
- **Scrolling menu labels & full folder analysis.** Long context-menu labels now clip and auto-scroll smoothly inside the menu, and right-clicking a folder → **Disk Analyzer: analyze selected items** now scans that folder and all contents inside it in the Disk Analyzer pane.

## Build 40 — Recent folders with pinning
- **Recents in the sidebar.** Shows only the final folders where you stopped to perform a file operation (opening files, creating, renaming, pasting, deleting, compressing, extracting, or inspecting file properties) — never folders you merely browsed through or opened as directories.
- **Pin, remove & clear.** Pin any recent folder straight into **Pinned** (no duplicates), remove individual entries with `×`, or clear all from **Settings → Recents** or the **Clear recent folders** command.
- **Customizable entry count.** Adjust **Max entries** in **Settings → Recents** (`0` to `50`, default `8`; `Off` disables tracking).

## Build 39 — Plugin panes, customizable tab bar & start on login
- **Dedicated plugin panes.** **Web**, **Disk Analyzer**, and plugin UI panels now open as full-area panes instead of floating modals, with switcher chips in the tab bar so you can jump between them and **Files** without losing state.
- **Clear Trash icon in Disk Analyzer.** Replaced the bare `×` with a crisp themed Trash icon, truncated long names so action buttons never clip, and added a `"Moved <name> to Trash"` status notice.
- **Customizable tab bar.** Added a **Tab Bar** card in Settings to configure **Position** (`Top` / `Bottom` / `Left` / `Right`), **Visibility** (`Always` / `Multiple` / `Hidden`), and **Size** (`Compact` / `Normal` / `Large`), plus a `Toggle tab bar visibility` Command Palette entry.
- **Start on login & startup options.** Added a dedicated **Startup & Background** card in Settings with **Start on login** (Windows per-user Run entry, no admin rights needed, removed automatically on uninstall), **Start hidden in tray** (launches with `--background` straight into the system tray at minimal RAM), **Restore last tabs**, and the existing **Keep running in background** toggle.

## Build 38 — Lower plugin & background RAM
- **Leaner WASM plugin runtime.** Tuned `wasmtime` for low memory (no parallel compilation, lighter compiler, smaller reservations) and made the plugin engine unloadable so hiding all columns of a plugin or entering background mode frees its memory immediately.
- **Accurate RAM readout.** The performance HUD now reports `WorkingSetSize` (matching Task Manager's Memory column) instead of committed virtual memory, so background trimming shows up accurately.

## Build 37 — Keep running in background & system tray
- **Optional background mode.** Turn on **Settings → Keep running in background** so closing the window hides Trailmix to the Windows system tray instead of exiting, making **`Ctrl+Alt+E`** and `tm` reopen instantly.
- **Minimal background RAM.** While hidden, Trailmix hibernates WebView2 tabs, clears image/preview/analyzer/column caches, pauses folder watching and background polling, and trims its Windows working set.
- **System tray & Quit command.** Left-click the tray icon to open Trailmix, right-click for **Open Trailmix** / **Quit Trailmix**, or run **Quit Trailmix** from the Command Palette.

## Build 36 — Type-ahead scroll, Ctrl+Alt+E & leaner build
- **Type-ahead keeps the match visible.** Typing letters in a long folder now scrolls the list or grid view so the selected item stays on screen.
- **Global `Ctrl+Alt+E` shortcut (Windows installer).** The Start Menu shortcut now registers `Ctrl+Alt+E` to launch Trailmix when closed or bring the running window to the front when already open.
- **Faster startup & smaller binary.** Removed the test-only WAT parser from release builds, optimized cold heavy dependencies for size, avoided reading `session.toml` twice on startup, and deferred archive cache cleanup and update checks until after the first frame.

## Build 35 — Reliability & security fixes
- **Safer bulk renames & undo.** Fixed a rollback bug that could lose a file during a failed batch rename involving a swap, and failed undo restores now put the newer file back instead of leaving it hidden as `.trailmix-undo`.
- **Conflict queueing & live watching.** Overlapping copy/move conflicts now queue instead of cancelling the second job, navigating up to a parent folder keeps live updates running, and refreshing a deleted folder clears stale rows.
- **Shortcuts, CLI & themes.** Stealing a shortcut from an already-customized command now sticks, `tm -- -name` properly treats names after `--` as paths, theme imports reject path-traversal IDs, and grouped sorting keeps shared keys together.
- **Hardened archives, PDFs, WebView & plugins.** Removed untrusted zip pre-allocation and huge-PDF upscale floor, tightened WebView URL and GitHub plugin download checks, added buffer guards in the bundled plugins, and fixed the Windows uninstaller `PATH` cleanup.
- **Additional polish & edge-case fixes.** Preserved completed inverse steps on partial undo failure, restored right-clicking blank row space for the folder menu, honored Windows hidden attributes in search, fixed IPv6 SSHFS-Win ports and `Alt+Shift` shortcuts, validated glass theme tokens and non-finite plugin column widths, clamped session tab indices and folder-view stamps, made archive cache extraction atomic with a 64-bit key, fixed `HOME=/` drive grouping, guarded folder-size worker panics, and handled `.ICO`, large folder previews, empty duplicate groups, and icon edge cases.

## Build 34 — Keep Disk Analyzer & plugin modals open on inner clicks
- **Modal click handling.** Clicking empty space inside the Disk & Space Analyzer or a plugin UI modal no longer closes it; only clicking outside on the backdrop or pressing `×` dismisses it.

## Build 33 — Plugin settings cards & up-to-date check
- **Dedicated plugin settings cards.** Each plugin in **Settings → Plugins** now has its own bordered card with a separate actions row so buttons never overflow the Settings modal.
- **Skip redundant plugin updates.** Checking for updates when a plugin is already on the latest version now shows an "already up to date" notice instead of prompting to reinstall.

## Build 32 — Plugin-rendered UI, Disk Analyzer scrolling & update cleanup
- **Plugin-rendered UI (`ui` permission).** Plugins can now render native interactive modals (`open_ui` / `close_ui` with `Text`, `Row`, `Col`, `Button`, `Bar`, and `Divider` nodes, capped at 1,024 nodes / depth 16) so plugin UIs can evolve independently of Trailmix.
- **Scrollable Disk Analyzer list.** Fixed scrolling in the Disk & Space Analyzer modal by giving the scroll container a stable key (`da-scroll`) directly on the column.
- **Auto-clean old update installers.** Downloading a new Trailmix update now automatically removes previous `Trailmix-Setup-*.exe` files from `Temp\trailmix-update`.

## Build 31 — Live Disk Analyzer scan progress & in-place delete
- **Live scan updates.** Disk & Space Analyzer now streams live progress while scanning — showing scanned bytes, file/folder counts, and the current folder path in real time.
- **Delete directly from Disk Analyzer.** Move files or folders to the Trash right from the analyzer (`×` button); only the deleted item's parent chain is updated in the graph without re-scanning.

## Build 30 — Plugin update checks & full-drive Disk Analyzer scan
- **Plugin updates.** **Settings → Plugins** now has **Check for updates** and a per-plugin **Update** button, remembering each GitHub-installed plugin's source repo.
- **Full-drive Disk Analyzer graph.** Disk & Space Analyzer now walks every accessible entry without an artificial cap, builds an in-memory parent/child graph (`DiskGraph`), and lets you drill into folders, click bar segments, or jump via breadcrumbs instantly without re-scanning.

## Build 29 — Resizable columns and dedicated Disk & Space Analyzer UI
- **Resizable list columns.** Drag the divider on the left edge of **Size**, **Modified**, or any plugin column to resize it; widths are saved automatically.
- **Dedicated Disk & Space Analyzer UI.** Running `Disk Analyzer: analyze current folder` (`Mod+Alt+D`) now opens a full analyzer modal with a proportional stacked space bar, expandable folder tree, inline share bars, drill-down (`↑ Up` or click a folder), rescan, and quick-open buttons.

## Build 28 — Disk & Space Analyzer plugin and fs_stats API
- **New `fs_stats` plugin permission.** Plugins can now declare `fs_stats` to query file and folder byte sizes via `host.stat_size` (bounded walk, skips symlinks, never exposes file contents).
- **Disk & Space Analyzer plugin (`plugins/disk-analyzer`).** Analyzes the current folder (`Mod+Alt+D`), sums selected items, and populates a **Space Share** column with percentage share and formatted size.

## Build 27 — OS-native Web Browser plugin & floating Performance HUD
- **OS-native Web Browser plugin (`plugins/web`).** Installable WASM plugin backed by a sandboxed host WebView2 adapter (`trailmix-webview`): multi-tab browsing, HTTPS-only navigation guard, popup/download/permission blocking, editable URL bar (`Ctrl+L`), background audio preservation, manual `💤` tab hibernation + 5-minute auto-hibernation with scroll/video restore, and Settings toggles for **Web: Persist tabs** and **Web: Keep history**.
- **Floating Performance HUD.** Optional, draggable, window-bounded native HUD showing live CPU %, GPU VRAM, and private RAM across Trailmix and child processes, with a click-to-expand (`▾`) process-tree view and full Settings customization (CPU, GPU, Memory, refresh interval).

## Build 26 — Faster startup, OS clipboard paste, drag-out and rename fixes
- **Faster startup.** App icon generation and drive probing now run on background workers instead of blocking the UI thread, and startup settings/OS checks are deduplicated.
- **Paste from Desktop / Explorer.** Ctrl+V and right-click → Paste now read files from the system clipboard so you can copy files from outside Trailmix and paste them directly into a folder.
- **Drag-out defaults to Copy.** Dragging files out of Trailmix now copies by default instead of moving, and strips Windows `\\?\` verbatim path prefixes so external apps accept drops cleanly.
- **Clearer inline rename.** Renaming a file or folder now shows a distinct rounded input box with an accent border, and automatically focuses and selects the whole name.

## Build 25 — Quick Look, checksums, plugin install, SFTP on Windows
- **Quick Look.** Select one item and press Space: it opens large over the list (text with colours, images, PDF pages, folders). Space or Esc closes it; the arrow keys keep moving through the list.
- **Checksums.** Ctrl+Shift+P → "Show SHA-256 checksum", or Properties → Calculate, hashes a file in the background and lets you copy the result.
- **Folder size breakdown.** Properties on a folder now lists what takes the room, biggest first, with bars.
- **Install and share plugins.** Select a `.tmplugin` (or `.zip`) file and run "Install plugin from the selected file": you are shown what the plugin asks for before anything is installed. Settings → Plugins has a Share button that packs a plugin into one file to send.
- **SFTP on Windows.** `sftp://user@server/folder` in the address bar opens through SSHFS-Win (install it with WinFsp once, the app tells you how) and then behaves like any network folder.
- **Smaller download.** Release builds are now fully optimised and stripped.

## Build 24 — PDF preview, plugin columns
- **PDF preview.** Select a PDF with the preview pane on and its first page appears; use ‹ › in the pane to turn pages. Drawn by a built-in renderer (no extra software); files over 64 MiB and encrypted PDFs say so instead.
- **Plugin columns.** Plugins with the `columns` permission can add columns to the file list (switch them on in Settings → Plugins). Only rows you can see are computed, in the background, so lists stay fast.
- **Shortcuts reach plugins smartly.** A plugin is told whether it was started by a shortcut, the palette or the menu (and which keys). A plugin shortcut that cannot apply right now, for example nothing is selected, leaves the key to the app instead of swallowing it.

## Build 23 — Tab drag preview
- **Dragging a tab shows a preview** that follows the pointer. A tab is never pulled out while the pointer is over the app: it only reorders. Drag it outside the window and the preview says "release to open in a new window"; the new window opens when you let go.

## Build 22 — Theme editor, servers, plugin menus, fixes
- **Theme editor.** Settings → Theme → "Edit colours…" (or Ctrl+Shift+P → "Edit theme colours"): change any colour and the app follows as you type, name it and Save. Your themes appear next to the built-in ones and live in the Themes folder as plain `.toml` files; drop such a file on the editor to import one, share the file to export one.
- **Connect to a server.** Ctrl+Shift+P → "Connect to server" (or type into the address bar): `smb://server/share` or `\\server\share` on Windows opens the share directly; on Linux it is mounted through GVfs (`gio mount`), which also handles `sftp://`. The place is pinned in the sidebar. SFTP is not built in on Windows and says so.
- **Plugin menu items.** A plugin command with `menu = "file"` (or `folder`, `any`, `background`) in its plugin.toml now also appears in the right-click menu. Settings → Plugins has an "Open plugins folder" button and shows each plugin's command count.
- **Fixed:** drive roots no longer show as `\\?\E:\`.
- **Fixed:** dragging a tab out into its own window now happens as soon as you pull it below the bar, without waiting for the mouse button to be released inside the app.

## Build 21 — Workspaces, remembered folds, tabs in their own window
- **Workspaces.** Ctrl+Shift+P → "Save workspace" stores your open tabs (and split view and pins) under a name made from their folders. Later, type "Workspace" in the palette to open one, or "Delete workspace" to remove it.
- **Folded groups are remembered** for each folder, also after you close the app: fold "Images" once and it stays folded there.
- **Drag a tab out into its own window.** Drag a tab down, well below the tab bar, and let go: it opens in a new window and closes here. The last tab and pinned tabs stay put.

## Build 20 — Browse zip files, richer previews
- **Open a zip like a folder.** Press Enter (or double-click) on a .zip: it unpacks safely into a temporary copy and opens in a new tab. The zip itself is never changed; use Extract to keep files. Temporary copies are cleaned up after three days.
- **Code preview is coloured.** Rust, C-family, JavaScript/TypeScript, Python, shell, config, JSON, SQL and HTML/XML files show comments, strings, numbers and keywords in the theme's colours.
- **Image preview zoom.** −, Fit and + above a previewed image; zoomed images scroll. (PDF preview needs a PDF renderer and is not included yet.)

## Build 19 — Redo, label filter, type to find
- **Redo.** Ctrl+Shift+Z or Ctrl+Y puts back what Undo took away (moves, renames, copies, deletes), and it can be undone again.
- **Colour labels:** right-click → "Colour label…" lists the colours; Ctrl+Shift+P → "Show only red labels" (and the other colours) narrows the folder to that label, and "Show all" clears it.
- **Type to find.** Just start typing a name in the file list and the first file that starts with it is selected (the text resets after a second). Ctrl+F still filters and searches subfolders.

## Build 18 — Mouse multi-select, scrolling tabs, restart after update
- **What's new now always opens after an update.** It used to compare against the CI build number and could stay shut; every new section is shown once.
- **Select several files with the mouse:** Ctrl- or Cmd-click toggles a file, Shift-click selects a range, and the new **Select** button (top bar) makes every plain click toggle, so no keys are needed.
- **Many tabs scroll** inside the tab bar (plain mouse wheel or trackpad) instead of pushing the Group, theme and settings buttons off the window.
- **Updates install without any window** and Trailmix restarts by itself when done: it now closes itself, and the installer starts the new version once the files are in place.
- **Window: None really is none.** Turning Glass on no longer switches a system blur or acrylic on behind your back (it used to return after moving the window). Glass with Window set to None frosts a backdrop inside the window; pick Acrylic, Blur or Mica under Window for the system's glass.

## Build 17 — Custom update interval
- **Update interval is now a box** (Settings → Updates): type whole seconds (60 or more; 0 checks only at start) and press Apply.
- **The random delay is automatic.** Every check schedules the next one with a fresh random extra wait in milliseconds, so installs do not all contact GitHub together. There is no setting for it any more.

## Build 16 — Real glass, ten new themes, update schedule
- **Glass is now real.** Turning on Glass (Settings) asks the system for its blur of whatever is behind the window: acrylic on Windows 10 and 11, blur on Linux. You see your desktop through frosted panels, not a gradient. Where the system has no blur (macOS), Trailmix frosts a multi-colour backdrop of its own instead. The Window setting still overrides it.
- **Menus and dialogs stay readable** over a system material: they are nearly solid instead of letting the list show through.
- **Ten new themes** (Settings → Theme, now a grid of swatches): Nord, Dracula, Solarized Dark and Light, Gruvbox Dark and Light, Tokyo Night, Catppuccin Mocha and Latte, Rosé Pine.
- **Update schedule** (Settings → Updates): check at start only, or every 1, 6 or 24 hours, with a random extra delay (none, 5 s, 30 s or 2 min, stored in milliseconds) added after each interval.

## Build 15 — Release notes, and how to use what is new
- **This window.** It opens once after every update and lists what changed. Open it again any time: press Ctrl+Shift+P and type "What's new", or Settings → Version → What's new.
- **Check now** (Settings → Version) now says which version you run and which is the newest on GitHub, so a wrong "up to date" is easy to spot.
- **Pin a tab:** Alt+Shift+P, or Ctrl+Shift+P → "Pin or unpin tab". A pinned tab shows a ◆, refuses to close, and is still there after a restart.

## Build 14 — Tidier sidebar
- Drive rows now show the name, the free space and the usage bar on separate lines with equal space above and below, so a narrow sidebar can no longer overlap them.

## Build 13 — Grid view, labels, tabs, duplicates, folder sizes
- **Grid view.** Alt+G switches the current folder between list and thumbnail grid. Settings → Default folder view sets it for every other folder. Arrow keys move between tiles.
- **Colour labels.** Select files, then Alt+1 to Alt+7 for red, orange, yellow, green, blue, purple, gray. Alt+0 removes the label. Ctrl+Shift+P → "Label: …" does the same. A small dot shows beside the name, in the list and in the grid.
- **Tabs.** Drag a tab sideways to reorder it. Ctrl+Shift+T reopens the last closed tab. Pin tabs with Alt+Shift+P.
- **Find duplicate files.** Ctrl+Shift+P → "Find duplicate files in this folder" scans the folder and everything inside it. All copies but one are ticked; "Move selected to Trash" can be undone, and one copy of each file is always kept.
- **Folder sizes.** Settings → Folder sizes shows the size of each folder in the Size column, measured in the background.

## Build 8 — Faster updates, movable windows
- **Download updates automatically** (Settings → Updates): the update is fetched and checked in the background, so the status bar button installs it at once.
- **Movable windows.** Drag the title of Settings, Properties, Rename or Duplicates to move them.
- **Version** is shown in Settings → Version, with a Check now button.

## Build 5 — Updates from GitHub
- Trailmix checks GitHub Releases a few seconds after it starts. When a newer build exists, the status bar offers it; one click downloads, verifies and installs it.
- Sorting and grouping are remembered per folder, over a global default (Settings).
