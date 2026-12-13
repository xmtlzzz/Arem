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

Arem targets **Windows 11 x64**. [Download the portable release](https://github.com/xmtlzzz/Arem/releases/latest) or read the [installation and update guide](docs/PORTABLE.md). You can try the preview before enabling Explorer integration.

The 0.2.2 development build adds **Menu apps**. Filter and toggle native entries for files, backgrounds and the Windows New submenu. Save to apply. Only Arem visibility changes. The manager reads registrations on demand and never disables Explorer extensions.

For an experimental build with fewer image decoders, run `./scripts/package-lean.ps1 -Offline -Test` with dependencies cached. See the [build notes and local measurements](docs/phase-27-31-review.md) (Chinese). The standard Windows build remains available via `./scripts/package-windows.ps1`.

Run `./scripts/measure-cold-start.ps1 -Profile dist -Offline` to compare serial and parallel font lookup in fresh processes. This measures time to a hidden popup. For visible Explorer menus, run `arem-app.exe --menu-timings` before the tray process recycles. See [measurement details](docs/cold-start.md) (Chinese).

Version 0.2.1 defers the second window until a submenu opens and supports [virtual Shell folders](docs/virtual-folders.md). The optional Folder handler is off by default. In PowerShell, `$run = ./scripts/test-background.ps1 -Detached` runs checks in a hidden process. Inspect `$run.Output` and `$run.Diagnostics` for log paths. The graphics tests require a Windows graphics device and use hidden windows without sending desktop input.

Version 0.2 adds [local icon packs](docs/icon-packs.md), [native command identification](docs/native-identities.md), [expression functions](docs/expressions.md) and [file tools](docs/file-tools.md). Run `arem-app.exe --runtime` for the tray service and `arem-app.exe --edit` for a separate editor that requests a reload on save. Use the regular Studio window for live inspection.

## Quick Create

In **Custom Menu → Quick Templates**, select **Quick Create** and save. Right-click a folder or desktop background to create date, timestamp or GUID folders and TXT, Markdown, JSON, XML or HTML files. Edit each entry to customize its name using `{date}`, `{time}` and `{guid}`. File contents are literal UTF-8 text. Collisions get numbered names. Previewing these actions never writes to disk.

## Copy tools, Go to and Folder menu

Add these optional presets in **Custom Menu → Quick Templates** and save. Existing configurations keep their layout.

- **Copy tools** offers paths, unique containing folders, file URIs and Markdown links for selections. On a folder background it offers the current folder and its parent.
- **Go to** adds nine shell locations and four Windows Settings shortcuts. Each entry can be edited or removed.
- **Folder menu** indexes up to three levels on a fixed local drive in the background. Each menu shows up to 32 child folders and an action to open the current folder. Use **Refresh folder preview** to request an update.

See the [comparison and test results](docs/phase-11-13-review.md), [core benchmarks](docs/bench.md) and [portable update and rollback guide](docs/PORTABLE.md).

## Scenes, checks and recovery

- **Custom Menu** can group secondary commands by scene. Auto uses file extensions. Shift restores the ungrouped layout unless a native bypass takes precedence. Scenes default to off. [Scene behavior](docs/scenes.md)
- **Native rules** can check for duplicates, conflicts, overrides and missing local programs. Capture a menu first to check matches in that sample.
- **System integration** includes undo, redo, a draft summary, recovery, export and timing percentiles. Three consecutive presentation failures temporarily return Explorer menus to Windows. Arem retries after 30 seconds. [Behavior and measurements](docs/phase-15-17-review.md)

## File tools and expressions

Choose **Custom Menu → Quick Templates → File Tools** for extension changes, batch filename prefixes and selection inversion. Both rename operations show a preview before committing. Inversion requires the updated Explorer extension and a live source view. See [file tools and rollback limits](docs/file-tools.md).

Use file size, attributes, timestamps and conditional functions in rules or labels. For example, `has_ext('txt') && defined(sel.size) && sel.size < 1024` checks the first selected item for a TXT file smaller than 1 KiB. See [expression reference](docs/expressions.md).

Long menus choose the fewest columns that fit the work area, with wheel and edge scrolling as a fallback. Tray startup defers popup creation until first use. See [measurements and comparison](docs/phase-14-review.md).

## Menu Inspector

With Explorer integration enabled, choose **Menu Inspector → Capture next menu**. Within 60 seconds, right-click a file, folder or background in Explorer. Expand any submenus you need and dismiss the menu. Select a captured command to review its original path and matching rules. Drag it onto a sibling in the same section to place it before that item. The original stays on the left. The preview shows the draft without running commands.

Paths and menu contents stay in the Studio window until you clear the snapshot or close Studio. Saving a rule persists its match criteria, which can include personal information in titles. In **Native Menu Rules**, turn on compact mode to hide duplicates of available quick actions. Search still finds these commands. New presets enable this option while existing configurations keep their previous layout.

Choose **Native Menu Rules → Group third-party commands by category** to add five editable rules for archives, editors, transfers and cloud, security and developer tools. Review the preview and save to apply. Use `find` to match changing titles, for example `find = ['Compress to "*.zip"', '!*private*']`. System Integration reports overlapping Arem and Nilesoft Shell registrations. It does not change either extension.

### Conditional rules

Native and custom entries share selection, extension, Shift and expression filters. Choose **Same extension (multiple)** (`selection = "same_extension"`) for two or more files with a matching nonempty suffix. The extension list applies to every path. Try the two Rust files in the matching preview, then switch to the mixed selection to compare.

In a native rule, use `operation = { type = "place_after", title = "Open with" }` or `place_before` to position a command relative to a unique, enabled sibling in the same section. Always use the original title. To add dividers use `operation = { type = "add_separator", position = "both" }`. Other positions are `before` and `after`. Leading, trailing and duplicate separators are removed.

## Menu modules

In **System Integration → Menu modules**, choose **Create batch copy example**. Select the multiple selection preview to see the [new submenu](examples/batch-copy.toml), then save to apply. It copies names, stems, full paths or forward-slash paths, one per line. The included example uses Chinese labels you can edit in the file.

Place trusted TOML files in `%APPDATA%\Arem\imports` and add them by filename. Each file can provide `[[items]]` with children and `[[native_rules]]`. Arem appends them after the main rules in declaration order. Refresh modules after external edits. Saving or exporting the main configuration preserves references only. Copy the imports directory when moving your configuration.

```toml
[[imports]]
file = "batch-copy.toml"
enabled = true
```

Run `arem-app.exe --check-config <config.toml>` to parse the file and its enabled modules without connecting to the running app. Exit codes are 0 for success, 1 for a load error and 2 for incorrect usage. This check does not execute commands or validate installed applications.

## Features

- Match built-in and third-party commands by title, verb, and original parent menu. Hide, rename, regroup, reorder, or change their icons.
- Filter custom actions by file type, extension, or selection count. Launch programs, copy text, open URLs, or run scripts.
- Type to search across submenus. Use the quick action bar for cut, copy, paste, rename, delete, and properties.
- Fit long menus to the monitor’s work area. When the list still overflows, use the wheel, hover over the top or bottom edge, or press Page Up or Page Down. The menu keeps the scrollbar hidden.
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

After dismissing a menu, run `.\target\debug\arem-app.exe --menu-timings | Out-String` in PowerShell to read [menu timings](docs/phase-18-review.md) from the resident app without opening Studio. The output includes the last display and median and P95 times over up to 128 valid samples.

## Enable File Explorer integration

> **Finish file operations before restarting Explorer.** The taskbar briefly disappears and folder windows may close.

1. Keep `arem-app.exe` and `arem_hook.dll` from the same build together in a permanent folder. Start Arem Studio from that folder.
2. Open **System Integration** and check that Studio found the DLL and the named pipe is listening.
3. Select **Enable Classic Menu** if classic mode is off, then **Register Hook**. Check that **Enable Arem** is on.
4. Once file operations have finished, select **Restart Explorer** and right-click a file.

**Bypass once.** Hold `Win` or `Ctrl + Shift` while right-clicking. Other installed menu extensions may still apply. Explorer also falls back to its existing menu when Arem is disabled or unavailable.

**Remove integration.** Before moving or deleting the DLL, select **Unregister Hook**, restart Explorer when safe, then quit Arem from the tray. Registration affects the current user only. Arem restores the previous classic menu setting only when it enabled classic mode, has a valid backup, and the value is unchanged.

## Optional taskbar menu

Open **System Integration → Empty taskbar space**, select **Ctrl + right-click** or **Right-click**, and save. The default is **Off**. Pause briefly over a blank part of the Windows 11 taskbar before clicking. Hold **Ctrl + Shift** to use the original menu. Buttons and the notification area are excluded. Arem passes through clicks when it cannot verify the hit, including on some auto-hidden taskbars.

The resident application handles this menu independently of the Explorer DLL. Add a top-level custom command with the **Taskbar** target and select the taskbar preview in Studio. Ordinary file rules and file quick actions stay out of this menu. Pause or quit Arem to disable it.

The **Windows** submenu includes desktop toggle, minimize all, undo minimize all, cascade and two tiling options. Arranging windows can affect multiple monitors. Undo minimize all does not undo tiling.

Run `./scripts/package-windows.ps1` in PowerShell on Windows x64 to build and verify a portable ZIP and SHA-256 file in `target/dist`. See the [portable guide](docs/PORTABLE.md) for updates and rollback.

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

Use `sel.is_unc` to require all selected paths to be UNC, or `sel.has_unc` for any UNC path. On a folder background these check the current folder. The `@sel.root` template returns the drive or share root of the first path or current folder. Mapped drives use drive-letter semantics.

## Architecture and scope

[arem-hook](crates/arem-hook) reads the native menu in Explorer. [arem-app](crates/arem-app) runs the GPUI menu and Studio in a separate process. [arem-core](crates/arem-core) resolves rules and command arguments. [arem-win](crates/arem-win) provides named pipes, registry access, icons, and window positioning.

Native submenus load on demand by default. Older components and certain custom quick actions require a full menu capture. Arem supports files, directories, drives, folder and desktop backgrounds, and optional empty taskbar space. The rule design takes inspiration from Nilesoft Shell. Arem uses its own TOML format and cannot import NSS scripts directly.

```powershell
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
```

## License

[MIT License](LICENSE) © 2026 xmtlzzz
