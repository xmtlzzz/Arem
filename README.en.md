<p align="center">
  <img src="assets/arem-icon-256.png" width="96" height="96" alt="Arem">
</p>

<h1 align="center">Arem</h1>

<p align="center"><strong>A lightweight, customizable Windows 11 context menu and visual editor built with Rust and GPUI</strong></p>

<p align="center"><a href="https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4"><img src="https://img.shields.io/badge/release-v0.2.4-2ea44f?style=flat-square" height="20" alt="Release v0.2.4"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?style=flat-square&logo=windows11&logoColor=white" height="20" alt="Windows 11 x64"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/Rust-1.100.1%20%2B%20GPUI-CE422B?style=flat-square&logo=rust&logoColor=white" height="20" alt="Rust + GPUI"></a> <a href="https://github.com/xmtlzzz/Arem/actions/workflows/windows.yml"><img src="https://img.shields.io/github/actions/workflow/status/xmtlzzz/Arem/windows.yml?branch=main&style=flat-square&label=CI" height="20" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" height="20" alt="MIT License"></a></p>

<p align="center"><a href="README.md">简体中文</a> · English · <a href="https://xmtlzzz.github.io/Arem/">Website</a></p>

![Arem Studio visual editor with live preview](docs/images/arem-studio-en.png)

<p align="center"><sub>Arem Studio: edit on the left, preview live on the right. Menu Inspector captures a real Windows context menu and explains why each rule hit, was shadowed, or missed.</sub></p>

Arem turns the Windows 11 context menu into a workspace you can compose: pin **Open in Terminal** to the top, tuck rarely used shell commands into a submenu, or show a tool only for the file types you care about. No `.nss` file to hand-write — arrange it in Studio, preview it live, and save.

**v0.2.4** defaults fresh installations (when no `config.toml` exists) to the **Win32 native** renderer for low resident memory and near-native speed out of the box. Existing configurations retain their renderer (older files omitting `native_renderer` keep GPUI), and you can switch anytime in Studio → System integration → Menu renderer. In v0.2.2 the standalone tray process used **1.98 MiB** at idle; v0.2.4 suppresses IME startup on non-search popups so post-close memory stays at **3.61–3.66 MiB**. GPUI starts only when opening Studio or falling back for compatibility.

## Why Arem?

| What you get | Why it matters |
| --- | --- |
| **Visual GPUI Studio + live preview** | No hand-written `.nss` configuration. Compose menus, themes and layouts with instant feedback; Menu Inspector captures a real context menu and explains every **hit, shadowed rule, and miss**. |
| **Optional lightweight tray** | In Win32 mode, `arem-runtime.exe` runs without Direct3D or GPUI. The v0.2.1 GPUI process used **94.31 MiB** of private memory after the first popup. Idle and first-popup samples measure different states and cannot establish a percentage saving. |
| **On-demand submenus** | On warm reuse in v0.2.2 Win32, the internal display stage took **4.16 ms**. Median mouse-up to pixel change was **162.47 ms** in the standard scenario, compared with **163.29 ms** for Windows and **210.67 ms** for Nilesoft on the same machine. |
| **Non-invasive and reversible in seconds** | Registry writes stay under the current user's `HKCU`; Arem never touches `HKLM` or disables third-party extensions. Bypass keys, paused takeover, a stopped process, or a missing DLL fall straight back to the Windows menu. A corrupt config is rejected on hot reload and degrades to defaults on cold start. |
| **A complete, extensible rule engine** | Conditional expressions with read-only file predicates (zero SMB blocking on UNC), Menu apps, local icon packs, split TOML modules (conflict preview + one-click undo), virtual folders, and an empty-taskbar menu. |

## What can it do?

| Need | How Arem handles it |
| --- | --- |
| **Tidy the existing menu** | Match built-in and third-party commands by title, verb and parent path; hide, rename, change icons, pin, group or reorder them. Dynamic titles can use `find` globs. |
| **Add your own tools** | Show commands by target type, extension and selection count; launch programs, copy text, open URLs or run scripts. |
| **Find a command fast** | The quick-action bar covers cut, copy, paste, rename, delete and properties; type to search across submenus. |
| **Fit long menus** | Lay out the fewest columns that fit the work area, preferring full expansion. Wheel, edge hover and keyboard paging remain when the list still overflows. |
| **Make it yours** | Preview themes, Acrylic opacity, fonts, density and spacing in Studio. The UI ships in Simplified Chinese and English. |

## Real-world workflows

- **Clean up "Open with" only** — hide Visual Studio Code under that one submenu without touching the same title elsewhere: `parent_path = ["verb:openwith"]`.
- **Tools that match the file** — right-click `report.pdf` and copy `report`; or show a command only when the first item is a TXT file smaller than 1 KiB via `where_expr`.
- **Debug “why didn’t my rule apply?”** — capture one real menu, inspect hit order, which Hide rule shadowed it, and the exact reason a rule missed. Drag an item before a sibling to reorder it.
- **Add your own taskbar entry** — enable `Ctrl + right-click` under **System Integration → Empty taskbar space**, then add commands with `targets = ["taskbar"]`. No Explorer restart required.

## Benchmarks (vs Windows 11 native & Nilesoft Shell `1.9.18`)

v0.2.4 adds [early popup prewarm](docs/early-popup-prewarm.md) (standard cold P50 down to **505.73 ms**, `+2.03 ms` vs native and `223.41 ms` faster than Nilesoft) and opt-in [custom-first menus & light icons](docs/file-menu-modes.md) (`:images`, `:archives`, `:documents`, and session `:slow` learning — **23–35 ms** cold first frame, off by default). The table below keeps the audited v0.2.2 D-01 (239/240-sample) baseline.

Same machine, same isolated folder, same `sample.txt`; all three products sampled in alternating rotation. **Every sample is kept — no slow samples removed.** Latency is the P50 from right-button release to pixel change; memory and Explorer deltas come from the same environment.

![Latency comparison](docs/images/benchmark-latency.svg)

| Scenario (same-machine P50) | Arem | Windows 11 native | Nilesoft Shell 1.9.18 |
| --- | ---: | ---: | ---: |
| Standard cold · release → pixel | **536.39 ms** | 518.32 ms | 725.64 ms |
| Standard warm reuse · release → pixel | **162.47 ms** | 163.29 ms | 210.67 ms |
| No third-party COM, cold · release → pixel | **412.71 ms** | 410.36 ms | 593.19 ms |
| Resident tray private memory · cold | **1.98 MiB** (0 graphics DLLs) | — (lives in Explorer) | — (lives in Explorer) |
| Explorer memory delta · first open | +8,256 KiB | +8,120 KiB | +11,936 KiB |

![Memory and Wave 1–5 evolution](docs/images/benchmark-memory-evolution.svg)

> **How to read these numbers.** Latencies are from the D-01 retest (commit `8bf761c`); Explorer deltas are from the A-02 baseline (`cedb8a7`) at first open. **Layer 1** is Arem-internal probe→visible time: **31.93 ms** cold (**25.27 ms** with v0.2.4 early prewarm) and **17.42 ms** warm reuse (display stage **4.16 ms**). **Layer 2** is the user-perceived release-to-pixel path and includes Windows' own native-menu initialization. Standard cold is **536.39 ms** (**505.73 ms** with v0.2.4 prewarm), while bare Windows already needs **518.32 ms** (**410.36 ms** with third-party COM blocked); Arem adds about **18.07 ms** (**2.35 ms** without third-party COM). Warm reuse matches native and beats Nilesoft by **48.20 ms**. We do **not** claim full-menu cold end-to-end `< 150 ms` (**23–35 ms** applies only to opt-in `custom_first_extensions`). Fresh v0.2.4 configs default to `native_renderer = "enabled"` while existing configs keep their prior setting. After 30 consecutive popups, resident private memory peaks at **5.027 MiB**. Full methodology, limits and raw samples: [performance report](docs/performance.md) (Chinese) and [Wave 1 baseline](docs/baselines/wave1-cedb8a7/).

D-01 recorded **239/240** valid samples: 15/15 standard cold, 30/30 warm reuse, and 14/15 no-third-party-COM cold. Every slow sample remains in the raw CSV. Tests never modify `HKLM`; third-party COM was blocked temporarily under `HKCU` and restored.

Explorer deltas in the table are A-02 **first-open** values; the same baseline's 30-open cumulative deltas are Arem `+14,452 KiB`, native `+13,068 KiB`, and Nilesoft `+22,896 KiB`.

## UI and architecture

<p align="center">
  <img src="docs/images/arem-popup-preview.png" width="760" alt="Arem Acrylic popup with a floating expanded submenu">
</p>

<p align="center"><sub>Acrylic popup + floating expanded submenu: quick actions, groups, icons and keyboard navigation keep the native feel.</sub></p>

<p align="center">
  <img src="docs/images/architecture-split.svg" width="880" alt="Arem three-binary architecture">
</p>

- **`arem-runtime.exe`** — zero-graphics resident tray, IPC, settings and rules, taskbar menu, and the Win32 native-menu bridge.
- **`arem-app.exe`** — GPUI Studio, live preview, Menu Inspector, and the on-demand `--compat-server` compatibility renderer.
- **`arem_hook.dll`** — the Rust Shell extension inside Explorer, handling `HMENU` capture and lazy submenu loading.

## Safe, reversible, auditable

- **Current user only** — registration, classic-menu state and virtual-folder associations live in `HKCU`. Arem never edits `HKLM`, uninstalls or disables other context-menu extensions.
- **Bypass any time** — hold `Win` or `Ctrl + Shift` while right-clicking, or change `escape_key` to `shift`, `alt` or `none`.
- **Fail open** — if Arem is stopped, disabled, unreachable, or three popups fail in a row, Explorer gets its native menu back; Arem retries after 30 seconds.
- **Clean removal** — the installer stops the resident process and unregisters the Hook before removing files, then asks whether to delete your personal settings; the portable build can run `Update-Arem.ps1 -InstallDir <folder> -Uninstall`. Arem restores the classic-menu setting only when it enabled it, has a valid backup, and the value is unchanged.

## Scope and design boundaries

- Arem uses **its own TOML format**. The rule design is inspired by Nilesoft Shell, but **`.nss` scripts cannot be imported directly**. System Integration reports overlapping registrations and changes neither side.
- Fresh v0.2.4 installs default to **Win32 native** (existing configs keep their renderer); Studio lets you switch between **GPUI**, **Win32 trial**, and **Win32 native** anytime. The native mode covers any local file, a single folder, local drives, folder/desktop blanks, and local multi-selections. Transparent themes, icon packs, virtual folders, UNC paths, and screen readers still hand off to `--compat-server` automatically.
- The update script never checks on a schedule and contacts the official Releases only when you run it.
- **Manual updates in Studio** — **System Integration → Software Updates → Check for updates** is the only path that contacts GitHub Releases. Downloads are verified locally with SHA-256, an ECDSA P-256 update signature, and a PE check; installed builds upgrade silently in place and reopen Studio, while portable builds open the standard setup wizard. No background polling.

## Quick start

> The v0.2.4 installer, executables and DLL do not carry a Windows Authenticode certificate; each package includes a `.sha256` checksum and an ECDSA P-256 update signature (`.sha256.sig`). [Verify your download](https://xmtlzzz.github.io/Arem/?lang=en#verify) before running it.

Starting with v0.2.4, Studio and the portable updater automatically verify the ECDSA P-256 signature over the versioned filename and digest before installing an online update. Missing or invalid signatures stop the update. Update signatures are separate from Windows Authenticode. See the [release signing guide](docs/release-signing.md).

1. Download **`Arem-0.2.4-windows-x64-setup.exe` (recommended)** from [Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4) and run it. The wizard registers the context-menu Hook, enables the classic menu, and configures sign-in startup by default. It installs per user under `%LOCALAPPDATA%\Programs\Arem` without a UAC prompt.
   Portable users can download `Arem-0.2.4-windows-x64.zip`, extract it to a permanent folder, and keep `arem-app.exe`, `arem-runtime.exe` and `arem_hook.dll` together.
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
| `arem-runtime.exe` | Resident tray, IPC, rules and taskbar menu; no GPUI / Direct3D. |
| `arem-app.exe` | Studio, live preview, Menu Inspector, and on-demand compatibility rendering. |
| `arem_hook.dll` | Shell extension inside Explorer; captures native menus and lazy submenus. |

### Before upgrading

- The installer calls `arem-runtime.exe --stop-resident` before replacing program files, so an in-place upgrade does not fight the running tray. Your config and icon packs are preserved.
- Portable users should save the Studio draft, back up the whole `%APPDATA%\Arem` folder (including `imports` and `icons`), and use `Update-Arem.ps1` or extract the full new package; **replace all three binaries together**, never mix builds.
- Uninstalling stops the resident process, unregisters the Hook, and asks whether to delete `%APPDATA%\Arem` (No by default).

### Menu renderer and maintenance commands

Choose **System Integration → Menu renderer** to switch between `GPUI`, `Win32 trial`, and `Win32 native` (default for fresh v0.2.4 installs). The matching TOML key is `[behavior] native_renderer = "off" | "trial_local_files" | "enabled"`.

The installer and uninstaller use the zero-GPU `arem-runtime.exe` commands, which you can also run manually:

| Command | Purpose |
| --- | --- |
| `--stop-resident` | Ask the listening resident instance to exit gracefully and wait for the pipe to be released; returns 0 when nothing is running. |
| `--register-hook` | Register the sibling `arem_hook.dll` for the current user. |
| `--unregister-hook` | Unregister the Hook and restore Arem-owned classic-menu state from its backup. |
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
