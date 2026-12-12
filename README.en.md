<p align="center">
  <img src="assets/arem-app.png" width="108" height="108" alt="Arem crab claw icon">
</p>
<h1 align="center">Arem</h1>
<p align="center">
  A customizable Windows 11 context menu and visual editor built with Rust and GPUI
</p>
<p align="center">
  <a href="README.md">简体中文</a> · English · <a href="LICENSE">MIT License</a>
</p>

Arem lets you arrange File Explorer commands around your workflow. Put “Open in Terminal” at the top, move rarely used commands into a submenu, or show a tool only for certain file types. Edit rules in **Arem Studio**, try them in the live preview, and save to apply.

Arem targets **Windows 11 x64** and is under active development. You can try the preview before enabling Explorer integration.

## Features

- Match built-in and third-party commands by title, verb, and original parent menu. Hide, rename, regroup, reorder, or change their icons.
- Filter custom actions by file type, extension, or selection count. Launch programs, copy text, open URLs, or run scripts.
- Type to search across submenus. Use the quick action bar for cut, copy, paste, rename, delete, and properties.
- Fit long menus to the monitor’s work area. Arem tries a single column, tighter spacing, then two columns. Hover over the top or bottom edge to scroll if the list still overflows.
- Preview themes, opacity, fonts, and spacing in Studio. The interface supports English and Simplified Chinese.

## Build and preview

Install Git, Rust via rustup with the MSVC toolchain, and Visual Studio Build Tools with the **Desktop development with C++** workload and Windows SDK. The [toolchain file](rust-toolchain.toml) pins Rust 1.100.1.

```powershell
git clone https://github.com/xmtlzzz/Arem.git
Set-Location Arem
cargo build --locked --workspace
.\target\debug\arem-app.exe --preview-popup
```

The preview uses a sample file and leaves the Shell extension unregistered on a fresh installation. Omit `--preview-popup` to open Studio or use `--daemon` for tray-only mode. If Arem is already running, the existing instance handles Studio and preview requests.

## Enable File Explorer integration

> **Finish file operations before restarting Explorer.** The taskbar briefly disappears and folder windows may close.

1. Keep `arem-app.exe` and `arem_hook.dll` from the same build together in a permanent folder. Start Arem Studio from that folder.
2. Open **System Integration** and check that Studio found the DLL and the named pipe is listening.
3. Select **Enable Classic Menu** if classic mode is off, then **Register Hook**. Check that **Enable Arem** is on.
4. Once file operations have finished, select **Restart Explorer** and right-click a file.

**Bypass once.** Hold `Win` or `Ctrl + Shift` while right-clicking. Other installed menu extensions may still apply. Explorer also falls back to its existing menu when Arem is disabled or unavailable.

**Remove integration.** Before moving or deleting the DLL, select **Unregister Hook**, restart Explorer when safe, then quit Arem from the tray. Registration affects the current user only. Arem restores the previous classic menu setting only when it enabled classic mode, has a valid backup, and the value is unchanged.

## Example rules

Studio writes settings to `%APPDATA%\Arem\config.toml`. Save pending edits before editing the file and use **Reload Settings** afterward. Review any shared configuration before loading it because rules can launch programs and run scripts.

The first rule copies `report` when you select `report.pdf`. The second hides Visual Studio Code only under “Open with”.

```toml
[[items]]
id = "copy-file-stem"
title = "Copy name without extension"
position = "top"
condition = { targets = ["file"], selection = "single" }
action = { type = "copy_text", template = "@sel.stem" }

[[native_rules]]
id = "hide-vscode-under-open-with"
title = "Visual Studio Code"
parent_path = ["verb:openwith"]
operation = { type = "hide" }
```

Use a unique `id` for every rule. Remove the corresponding empty `items = []` or `native_rules = []` declaration before adding the first entry. Omit `parent_path` to match at any depth or set it to `[]` to target the root menu. See the [built-in presets](crates/arem-core/src/presets.rs) for more examples.

## Architecture and scope

[arem-hook](crates/arem-hook) reads the native menu in Explorer. [arem-app](crates/arem-app) runs the GPUI menu and Studio in a separate process. [arem-core](crates/arem-core) resolves rules and command arguments. [arem-win](crates/arem-win) provides named pipes, registry access, icons, and window positioning.

Native submenus load on demand by default. Older components and certain custom quick actions require a full menu capture. Arem supports files, directories, drives, and folder and desktop backgrounds. Taskbar menus remain unchanged. The rule design takes inspiration from Nilesoft Shell. Arem uses its own TOML format and cannot import NSS scripts directly.

```powershell
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
```

## License

[MIT License](LICENSE) © 2026 xmtlzzz
