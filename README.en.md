<p align="center">
  <img src="assets/arem-icon-256.png" width="96" height="96" alt="Arem">
</p>

<h1 align="center">Arem</h1>

<p align="center"><strong>A lightweight, customizable Windows 11 context menu and visual editor built with Rust and GPUI</strong></p>

<p align="center"><a href="https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9"><img src="https://img.shields.io/badge/release-v0.2.9-2ea44f?style=flat-square" height="20" alt="Release v0.2.9"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?style=flat-square&logo=windows11&logoColor=white" height="20" alt="Windows 11 x64"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/Rust-1.100.1%20%2B%20GPUI-CE422B?style=flat-square&logo=rust&logoColor=white" height="20" alt="Rust + GPUI"></a> <a href="https://github.com/xmtlzzz/Arem/actions/workflows/windows.yml"><img src="https://img.shields.io/github/actions/workflow/status/xmtlzzz/Arem/windows.yml?branch=main&style=flat-square&label=CI" height="20" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" height="20" alt="MIT License"></a></p>

<p align="center"><a href="README.md">简体中文</a> · English · <a href="https://xmtlzzz.github.io/Arem/">Website</a></p>

![Arem Studio visual editor with live preview](docs/images/arem-studio-en.png)

<p align="center"><sub>Arem Studio: edit on the left, preview live on the right. Menu Inspector captures a real Windows context menu and explains why each rule hit, was shadowed, or missed.</sub></p>

Arem turns the Windows 11 context menu into a workspace you can compose: pin **Open in Terminal** to the top, tuck rarely used shell commands into a submenu, or show a tool only for the file types you care about. No `.nss` file to hand-write — arrange it in Studio, preview it live, and save.

**v0.2.9** Selecting **Custom** under Studio Appearance now opens an inline visual custom theme editor with starting palette bases, six interactive color pickers (palette + HSLA/alpha sliders), and saved custom palette memory across preset switches; Custom Menu's **Applies to → Custom** keeps Custom selected and reveals target chips inline. Improves Win32 first-frame Chinese glyph prewarming, multi-monitor DPI seam reflow, flyout Escape/hit-test handling, installer mapped-DLL replacement rollback, and silent updater install-path verification.

## Why Arem?

| What you get | Why it matters |
| --- | --- |
| **Visual GPUI Studio + live preview** | No hand-written `.nss` configuration. Compose menus, themes and layouts with instant feedback; Menu Inspector captures a real context menu and explains every **hit, shadowed rule, and miss**. |
| **Optional lightweight tray** | In Win32 mode, `arem-runtime.exe` runs without Direct3D or GPUI and embeds its tray icon (`assets/arem-app.ico`). v0.2.9 background idle residency is **2.13 MiB / 180 handles** for the full menu and **2.22 MiB / 185 handles** for custom-first, with **0 graphics DLLs** in every idle state. The v0.2.1 GPUI process used 94.31 MiB of private memory after the first popup; idle and first-popup samples measure different states and cannot establish a percentage saving. |
| **On-demand submenus** | In v0.2.9, the full system menu had a warm P50 of **173.85 ms** (Windows classic 175.09 ms, Nilesoft 223.73 ms on the same machine) and cold P50 of **547.56 ms** (Windows classic 552.26 ms, Nilesoft 753.28 ms), still dominated by Explorer and third-party shell extensions. Opt-in custom-first brought the first screen to **20.05 / 19.77 ms** cold/warm while keeping the full system menu on demand. |
| **Non-invasive and reversible in seconds** | Registry writes stay under the current user's `HKCU`; Arem never touches `HKLM` or disables third-party extensions. Hook install and uninstall are serialized, and the named pipe uses a current-user-only DACL. Bypass keys, paused takeover, a stopped process, or a missing DLL fall straight back to the Windows menu. A corrupt config is rejected on hot reload and degrades to defaults on cold start. |
| **A complete, extensible rule engine** | Conditional expressions with read-only file predicates (zero SMB blocking on UNC, UNC icon-extraction guard), Menu apps, local icon packs, split TOML modules (conflict preview + one-click undo), virtual folders, and an empty-taskbar menu; `shell_command` supports `AREM_SEL_*` and safe PowerShell / cmd quoting templates. |

## What can it do?

| Need | How Arem handles it |
| --- | --- |
| **Tidy the existing menu** | Match built-in and third-party commands by title, verb and parent path; hide, rename, change icons, pin, group or reorder them. Dynamic titles can use `find` globs. |
| **Add your own tools** | Show commands by target type, extension and selection count; launch programs, copy text, open URLs or run scripts. |
| **Find a command fast** | The quick-action bar covers cut, copy, paste, rename, delete and properties; type to search across submenus. |
| **Fit long menus** | Lay out the fewest columns that fit the work area, preferring full expansion. Wheel, edge hover and keyboard paging remain when the list still overflows. |
| **Make it yours** | Preview themes, Acrylic opacity, fonts, density and spacing in Studio. The UI ships in Simplified Chinese and English. |
| **Accelerate file menus** | Configure `custom_first_extensions` in **Studio → System integration → File Menu Acceleration** with one-click built-in tokens (`:documents`, `:images`, `:archives`, `:folders`, `:multi`, `:slow`) plus custom extensions (comma, semicolon, space, or newline separated, preserving `:tokens`), and expand the collapsible advanced section for `fast_menu_extensions` and `light_icon_extensions` (auto-expanded when reached from Studio search). Studio search jumps straight to the section; `:folders` matches only a single local fixed-disk regular folder, `:multi` matches only 2–64 verified local items in the same parent folder, and both offer the localized **Full menu / 完整菜单** entry on the first screen. |
| **Run script commands safely** | `shell_command` receives `AREM_SEL_*` environment variables (plus newline-separated `AREM_SEL_PATHS` for multi-selection) and safe quoting templates `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` and `@sel.path_cmd` / `@sel.dir_cmd`; `launch` does not inject these variables. |
| **Multi-tab and live system fonts** | Multi-tab Explorer uses STA active-view matching with ±4 px pointer jitter tolerance; COM initializes lazily, releases after 5 seconds idle and backs off 250 ms when the pointer leaves Explorer. System font changes refresh live via `WM_SETTINGCHANGE`, and UNC icon extraction is guarded. |

## Real-world workflows

- **Clean up "Open with" only** — hide Visual Studio Code under that one submenu without touching the same title elsewhere: `parent_path = ["verb:openwith"]`.
- **Tools that match the file** — right-click `report.pdf` and copy `report`; or show a command only when the first item is a TXT file smaller than 1 KiB via `where_expr`.
- **Debug “why didn’t my rule apply?”** — capture one real menu, inspect hit order, which Hide rule shadowed it, and the exact reason a rule missed. Drag an item before a sibling to reorder it.
- **Add your own taskbar entry** — enable `Ctrl + right-click` under **System Integration → Empty taskbar space**, then add commands with `targets = ["taskbar"]`. No Explorer restart required.

## Benchmarks (v0.2.9 · 2026-12-24)

One local TXT file on Windows 11 with the classic menu and third-party extensions enabled. Each cell shows P50 / P95 in milliseconds from right-button release to the first pixel change. With 10 samples per cell, P95 is the maximum ([120 v0.2.9 samples CSV](docs/baselines/v0.2.9-menu.csv)).

| Full menu | Cold | Warm |
|---|---:|---:|
| Arem 0.2.9 | 547.56 / 626.93 | 173.85 / 191.49 |
| Windows 11 | 552.26 / 578.13 | 175.09 / 192.27 |
| Nilesoft 1.9.18 | 753.28 / 902.07 | 223.73 / 226.34 |

Arem's internal probe-to-visible median was 23.11 ms cold (12.11 ms display) and 16.23 ms warm, with 2.13 MiB / 180 handles / 0 GPU DLLs background idle residency. See [full results and historical runs](docs/performance.md).

With Custom First enabled for TXT and a 220 ms hover before the click, median cold / warm times were **20.05 / 19.77 ms** (19/20 custom-first hits; cold round 1 fell back cleanly to the full menu at 554.95 ms and is kept in P95). This measures only the initial custom commands and Full menu entry. Opening the full menu takes additional time.

### Configuring File Menu Acceleration in Studio

No hand-editing `config.toml` required: open **Studio → System integration → File Menu Acceleration** to toggle the built-in tokens `:documents`, `:images`, `:archives`, `:folders`, `:multi`, and `:slow`, and edit custom extensions in a comma/semicolon/space/newline-separated field that preserves `:tokens` and deduplicates case-insensitively. The advanced section for `fast_menu_extensions` and `light_icon_extensions` is collapsed by default and can be expanded manually; it auto-expands when reached from Studio search. The UI explains that both require the Win32 native renderer with native shell items enabled (`show_native_items = true`), and that `custom_first_extensions` takes precedence for matching extensions. `:folders` matches only a single selected local fixed-disk regular folder (skipping reparse points, UNC, shortcuts, multi-selection and background/desktop); `:multi` is off by default and matches only 2–64 verified local fixed-disk regular files/folders in the same parent folder (skipping UNC, shortcuts, reparse points and selections containing invalid items); both offer the localized **Full menu / 完整菜单** entry on the first screen, and file groups never make folders enter the custom first screen. Studio search reaches this section with keywords such as “file menu acceleration”, “custom_first”, “fast_menu”, “light_icon”, `:folders`, `:multi`, and `:slow`. See [File menu modes](docs/file-menu-modes.md).

> The earlier 2026-12-18 [early popup prewarm](docs/early-popup-prewarm.md) experiment and the [file menu modes](docs/file-menu-modes.md) notes remain in the documentation. The v0.2.4 (2026-12-19, commit `9e0a8a6`) and v0.2.2 D-01 (commit `8bf761c`, 239/240 valid samples) historical baselines are preserved in full in the [performance report](docs/performance.md); D-01 Explorer memory deltas come from the A-02 baseline (`cedb8a7`), with 30-open cumulative deltas of Arem `+14,452 KiB`, native `+13,068 KiB`, and Nilesoft `+22,896 KiB`. The `v0.2.5`, `v0.2.6` and `v0.2.7` packages are not Windows Authenticode-signed and still ship `.sha256` checksums plus ECDSA P-256 update signatures (`.sha256.sig`).

## UI and architecture

<p align="center">
  <img src="docs/images/arem-popup-preview.png" width="760" alt="Arem Acrylic popup with a floating expanded submenu">
</p>

<p align="center"><sub>Acrylic popup + floating expanded submenu: quick actions, groups, icons and keyboard navigation keep the native feel.</sub></p>

<p align="center">
  <img src="docs/images/architecture-split.svg" width="880" alt="Arem three-binary architecture">
</p>

- **`arem-runtime.exe`** — zero-graphics resident tray (with embedded `assets/arem-app.ico` icon), IPC over a current-user-only named-pipe DACL, settings and rules, taskbar menu, and the Win32 native-menu bridge; provides multi-tab Explorer STA active-view matching (±4 px pointer jitter tolerance), lazy COM initialization and 5-second idle COM release via `arem-win::taskbar`; `--stop-resident` exits gracefully and waits for the pipe to be released.
- **`arem-app.exe`** — GPUI Studio (including graphical File Menu Acceleration and search jump), live preview, Menu Inspector, and the on-demand `--compat-server` compatibility renderer; it responds to `StopResident` / `ReloadConfig`, exits with the resident process, does zero idle polling, and avoids duplicate taskbar hooks.
- **`arem_hook.dll`** — the Rust Shell extension inside Explorer, handling `HMENU` capture and lazy submenu loading; install/uninstall are serialized.

## Safe, reversible, auditable

- **Current user only** — registration, classic-menu state and virtual-folder associations live in `HKCU`. Arem never edits `HKLM`, uninstalls or disables other context-menu extensions; the named pipe uses a current-user DACL, and Hook installation is serialized to avoid races.
- **Bypass any time** — hold `Win` or `Ctrl + Shift` while right-clicking, or change `escape_key` to `shift`, `alt` or `none`.
- **Fail open** — if Arem is stopped, disabled, unreachable, or three popups fail in a row, Explorer gets its native menu back; Arem retries after 30 seconds.
- **Safe script arguments** — `shell_command` injects `AREM_SEL_*` environment variables and offers safe quoting templates `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` and `@sel.path_cmd` / `@sel.dir_cmd`; `launch` does not inject `AREM_SEL_*`.
- **Clean removal** — the installer stops the resident process and unregisters the Hook before removing files, then asks whether to delete your personal settings; the portable build can run `Update-Arem.ps1 -InstallDir <folder> -Uninstall`. Arem restores the classic-menu setting only when it enabled it, has a valid backup, and the value is unchanged.

## Scope and design boundaries

- Arem uses **its own TOML format**. The rule design is inspired by Nilesoft Shell, and **`.nss` scripts are not run directly as configuration**. System Integration reports overlapping registrations and changes neither side. Since v0.2.6, a best-effort `.nss` → Arem TOML migration helper is available through the offline `arem-app.exe --convert-nss <file.nss>` CLI and **System Integration → Import → Convert .nss**, with structured warnings and one-click undo; results need manual review and it is not a complete compatibility layer.
- Fresh configurations default to **Win32 native** since v0.2.4 (v0.2.5 / v0.2.6 / v0.2.8 / v0.2.9 keep the default; existing configs keep their renderer); Studio lets you switch between **GPUI**, **Win32 trial**, and **Win32 native** anytime. The native mode covers any local file, a single folder, local drives, folder/desktop blanks, local multi-selections, virtual folders, UNC network paths, local icon packs (SVG/PNG/ICO with light/dark variants and budgets), and alpha-preserving Acrylic / Mica / Transparent themes with opacity below 1.0, refreshing live when the system font changes via `WM_SETTINGCHANGE`. Under `enabled`, only active screen readers (plus non-local scenes in `trial_local_files`) still hand off to `--compat-server` automatically.
- The update script never checks on a schedule and contacts the official Releases only when you run it.
- **Manual updates in Studio** — **System Integration → Software Updates → Check for updates** is the only path that contacts GitHub Releases. Downloads are verified locally with SHA-256, an ECDSA P-256 update signature, and a PE check; installed builds upgrade silently in place and reopen Studio, while portable builds open the standard setup wizard. No background polling.

## Quick start

> The v0.2.9 installer, executables and DLL do not carry a Windows Authenticode certificate; each package includes a `.sha256` checksum and an ECDSA P-256 update signature (`.sha256.sig`). [Verify your download](https://xmtlzzz.github.io/Arem/?lang=en#verify) before running it.

Starting with v0.2.4, Studio and the portable updater automatically verify the ECDSA P-256 signature over the versioned filename and digest before installing an online update. Missing or invalid signatures stop the update. Update signatures are separate from Windows Authenticode. See the [release signing guide](docs/release-signing.md).

1. Download **`Arem-0.2.9-windows-x64-setup.exe` (recommended)** from [Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9) and run it. The wizard registers the context-menu Hook, enables the classic menu, and configures sign-in startup by default. It installs per user under `%LOCALAPPDATA%\Programs\Arem` without a UAC prompt.
   Portable users can download `Arem-0.2.9-windows-x64.zip`, extract it to a permanent folder, and keep `arem-app.exe`, `arem-runtime.exe` and `arem_hook.dll` together.
2. Launch Arem Studio, preview layouts, themes and commands, then save.
3. Open **System Integration** to confirm the Hook and classic-menu state. The installer already registered them; portable users should click **Enable Classic Menu** → **Register Hook** → **Enable Arem**, finish file operations, then **Restart Explorer**.

Build from source (Rust 1.100.1, pinned by [`rust-toolchain.toml`](rust-toolchain.toml)):

```powershell
git clone https://github.com/xmtlzzz/Arem.git; cd Arem
cargo build --locked --workspace
.\target\debug\arem-app.exe --preview-popup
```

For installation, bypass, removal and taskbar details, read the [getting-started guide](docs/getting-started.md) (Chinese). For updates, rollback and startup, see the [portable guide](docs/PORTABLE.md) (Chinese).

### What's in the box

| File | Role |
| --- | --- |
| `arem-runtime.exe` | Resident tray with embedded icon, IPC over a current-user named-pipe DACL, rules and taskbar menu; no GPUI / Direct3D. |
| `arem-app.exe` | Studio (including graphical File Menu Acceleration), live preview, Menu Inspector, and on-demand `--compat-server` compatibility rendering. |
| `arem_hook.dll` | Shell extension inside Explorer; captures native menus and lazy submenus; serialized install/uninstall. |

### Before upgrading

- The installer calls `arem-runtime.exe --stop-resident` before replacing program files, stopping the running tray and its `--compat-server` and waiting for the named pipe to be released. Your config and icon packs are preserved.
- Portable users should save the Studio draft, back up the whole `%APPDATA%\Arem` folder (including `imports` and `icons`), and use `Update-Arem.ps1` or extract the full new package; **replace all three binaries together**, never mix builds.
- Uninstalling stops the resident process, unregisters the Hook, and asks whether to delete `%APPDATA%\Arem` (No by default).

### Menu renderer and maintenance commands

Choose **System Integration → Menu renderer** to switch between `GPUI`, `Win32 trial`, and `Win32 native` (default for fresh configurations since v0.2.4). The matching TOML key is `[behavior] native_renderer = "off" | "trial_local_files" | "enabled"`.

The installer and uninstaller use the zero-GPU `arem-runtime.exe` commands, which you can also run manually:

| Command | Purpose |
| --- | --- |
| `--stop-resident` | Ask the listening resident instance to exit gracefully, also stop the on-demand `--compat-server`, and wait for the named pipe to be released; returns 0 when nothing is running. |
| `arem-app.exe --compat-server` | Compatibility renderer launched on demand by the resident runtime; responds to `StopResident` / `ReloadConfig`, exits with the resident process, does zero idle polling, and avoids duplicate taskbar hooks. |
| `--register-hook` | Register the sibling `arem_hook.dll` for the current user. |
| `--unregister-hook` | Unregister the Hook and restore Arem-owned classic-menu state from its backup. |
| `--cleanup` | Unregister the Hook, remove Arem startup, stop the resident process, restart Explorer, and report whether the old `arem_hook.dll` is still locked. |
| `--enable-classic-menu` / `--disable-classic-menu` | Toggle the Windows 11 classic context menu. |
| `--restart-explorer` | Explicitly restart Explorer to load the DLL. |

### Keyboard essentials

- `↑` / `↓` to move, `Home` / `End` for the ends, `Page Up` / `Page Down` to page.
- In multiple columns, `←` / `→` switch columns; `→` expands a submenu first. `Esc` steps back or closes.
- Type to search across submenus. Hold `Ctrl + Shift` or `Win` while right-clicking to bypass Arem.

## Documentation

| Area | Guides |
| --- | --- |
| **Getting started** | [Quick start](docs/getting-started.md) (Chinese) · [Portable install, update and rollback](docs/PORTABLE.md) (Chinese) |
| **Configuration & rules** | [Configuration and rules](docs/configuration-and-rules.md) (Chinese) · [Menu apps](docs/menu-apps.md) (Chinese) · [Expressions](docs/expressions.md) (Chinese) |
| **Appearance & productivity** | [Icon packs](docs/icon-packs.md) (Chinese) · [File tools](docs/file-tools.md) (Chinese) · [Menu scenes](docs/scenes.md) (Chinese) · [Virtual folders](docs/virtual-folders.md) (Chinese) |
| **Performance & development** | [Performance report](docs/performance.md) (Chinese) · [Development, testing and packaging](docs/development.md) (Chinese) |

## Contributing

Issues and pull requests are welcome. Read the [development guide](docs/development.md) (Chinese) first, then run `cargo fmt --all`, `cargo test --locked --workspace` and strict Clippy. For menu-behaviour changes, include a real right-click scenario or a Menu Inspector snapshot in the description.

## License

[MIT License](LICENSE) © 2026 xmtlzzz
