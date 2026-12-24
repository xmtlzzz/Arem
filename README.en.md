<p align="center">
  <img src="assets/arem-icon-256.png" width="96" height="96" alt="Arem">
</p>

<h1 align="center">Arem</h1>

<p align="center"><strong>A lightweight, customizable Windows 11 context menu and visual editor built with Rust and GPUI</strong></p>

<p align="center"><a href="https://github.com/xmtlzzz/Arem/releases/tag/v0.2.7"><img src="https://img.shields.io/badge/release-v0.2.7-2ea44f?style=flat-square" height="20" alt="Release v0.2.7"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?style=flat-square&logo=windows11&logoColor=white" height="20" alt="Windows 11 x64"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/Rust-1.100.1%20%2B%20GPUI-CE422B?style=flat-square&logo=rust&logoColor=white" height="20" alt="Rust + GPUI"></a> <a href="https://github.com/xmtlzzz/Arem/actions/workflows/windows.yml"><img src="https://img.shields.io/github/actions/workflow/status/xmtlzzz/Arem/windows.yml?branch=main&style=flat-square&label=CI" height="20" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" height="20" alt="MIT License"></a></p>

<p align="center"><a href="README.md">简体中文</a> · English · <a href="https://xmtlzzz.github.io/Arem/">Website</a></p>

![Arem Studio visual editor with live preview](docs/images/arem-studio-en.png)

<p align="center"><sub>Arem Studio: edit on the left, preview live on the right. Menu Inspector captures a real Windows context menu and explains why each rule hit, was shadowed, or missed.</sub></p>

Arem turns the Windows 11 context menu into a workspace you can compose: pin **Open in Terminal** to the top, tuck rarely used shell commands into a submenu, or show a tool only for the file types you care about. No `.nss` file to hand-write — arrange it in Studio, preview it live, and save.

**v0.2.7** is a full Studio and runtime refinement: Studio moves to **5 spaces** (`概览 / Overview`, `自定义菜单 / Custom Menu`, `右键整理 / Organize Menu`, `外观主题 / Theme`, `设置与集成 / Settings & Integration`), with a new Home dashboard with live preview and quick controls, a master-detail Custom Menu workbench, sub-tabbed long pages, floating toasts and modal confirm dialogs, plus a one-screen **4-step Onboarding Wizard (`向导 / Setup Guide`)** with pinned header/footer, live preview, spring progress bar, directional transitions and keyboard navigation (`Esc`, `←`, `→`, `Enter`). Spring-physics UI motion covers segmented controls, sub-tabs, sidebar navigation, theme preset cards and list rows while respecting `reduce_motion`, and real app icon extraction now works in Menu Apps and Custom Menu. On Windows, native font sizing and layout scaling (`theme.follow_system_font_size`, enabled on fresh configs and theme resets while legacy configs stay untouched) and localized Win32 menu strings land alongside hook unregister/cleanup with Restart Manager file-lock detection (`rstrtmgr.dll`), improved exit handoff and IPC/timings status, Windows Junction/symlink-aware DLL path matching, resilient Windows `atomic_write` retries, Low Integrity Level detection and diagnostics, and the external-target helper `scripts/dev-studio.ps1`. The 2026-12-20 / 2026-12-21 benchmark table and numbers below remain explicitly **v0.2.5** single-machine measurements (not relabeled as v0.2.7); the `v0.2.7` packages are still unsigned with Windows Authenticode and ship `.sha256` checksums plus ECDSA P-256 update signatures (`.sha256.sig`).

## Why Arem?

| What you get | Why it matters |
| --- | --- |
| **Visual GPUI Studio + live preview** | No hand-written `.nss` configuration. Compose menus, themes and layouts with instant feedback; Menu Inspector captures a real context menu and explains every **hit, shadowed rule, and miss**. |
| **Optional lightweight tray** | In Win32 mode, `arem-runtime.exe` runs without Direct3D or GPUI and embeds its tray icon (`assets/arem-app.ico`). v0.2.5 background idle residency is **2.16 MiB / 180 handles** for the full menu and **2.23–2.27 MiB / 185 handles** for custom-first (about 25% / 55 handles below v0.2.4's 3.01 MiB / 240 handles), with **0 graphics DLLs** in every idle state. The v0.2.1 GPUI process used 94.31 MiB of private memory after the first popup; idle and first-popup samples measure different states and cannot establish a percentage saving. |
| **On-demand submenus** | In v0.2.5, the full system menu had a warm P50 of **176.12 ms** (Windows classic 175.47 ms, Nilesoft 222.00 ms on the same machine), and warm P95 was **177.59 ms** versus classic 191.29 ms; cold P50 was **552.41 ms**, effectively tied with native 546.58 ms and still dominated by Explorer and third-party shell extensions. Opt-in custom-first brought the first screen to **24.20 / 22.36 ms** cold/warm while keeping the full system menu on demand. |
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

## Benchmarks (v0.2.5 · 2026-12-20)

Single-machine three-way measurements of the official Arem v0.2.5 portable package on 2026-12-20: Windows 11 Build 26200, AMD Ryzen 7 9700X (8 cores / 16 threads), NVIDIA GeForce RTX 5070, 3840×2160 @ 160 Hz; scene: one local `TXT` file with active third-party shell extensions; Win32 native renderer enabled (`native_renderer = "enabled"`); 10 cold and 10 warm alternating runs per product for the full system menu (60/60 valid), plus 10 cold and 10 warm runs for opt-in custom-first (20/20 valid, 20/20 hits), 80 valid samples total. Controls: Windows 11 classic menu and Nilesoft Shell 1.9.18. Metric: P50 from right-button release to a pixel change in the menu area (custom-first includes a **220 ms hover dwell** before right-click), P50 = mean of sorted samples 5 and 6, P95 = nearest-rank (max at n=10); no significance test, single-machine results only.

| Scenario (same-machine P50) | Arem v0.2.5 | Windows 11 classic | Nilesoft Shell 1.9.18 |
| --- | ---: | ---: | ---: |
| Full system menu · cold | **552.41 ms** | 546.58 ms | 738.30 ms |
| Full system menu · warm | **176.12 ms** | 175.47 ms | 222.00 ms |
| Custom-first lightweight first screen · cold (opt-in; 220 ms dwell) | **24.20 ms** | 483.62 ms* | 706.57 ms* |
| Custom-first lightweight first screen · warm | **22.36 ms** | 160.04 ms* | 197.15 ms* |
| Background idle residency (before first click) | Full menu **2.16 MiB / 180 handles**; custom-first **2.23–2.27 MiB / 185 handles** | Inside Explorer | Inside Explorer |

\* 2026-12-21 supplementary session (same machine, same single-TXT scene, 220 ms pointer dwell before right-click, n=10 cold / n=10 warm per product, 40/40 valid): Windows classic and Nilesoft have no custom-first mode, so these cells measure their **standard menu first screen**. Arem's custom-first first screen shows only lightweight custom commands and the Full menu entry; the content differs, so only first-screen appearance speed is compared. See section 0.4.1 of the performance report.

- **Full menu vs native**: cold is **+5.83 ms** (+1.1%, P95 598.03 vs 562.05 ms) — effectively tied, and the ~552 ms cold total is still dominated by Explorer and third-party shell extensions. Warm is **+0.65 ms** (+0.4%), but warm P95 is **177.59 ms** versus classic 191.29 ms (**13.70 ms lower**). Against Nilesoft, Arem is **185.89 ms (−25.2%)** faster cold and **45.88 ms (−20.7%)** faster warm, with lower Explorer CPU (warm 148.44 vs 171.88 / 210.94 ms).
- **Custom-first is an explicitly configured path (neither default out-of-the-box speed nor full-menu speed)**: enable the Win32 native renderer (fresh v0.2.5 installs default to `enabled`) and explicitly set `custom_first_extensions` (for example `["txt"]`, or tick it in Studio → System integration → File Menu Acceleration). After a **220 ms** pointer dwell on a matching file, the first screen renders only the matched custom commands and the localized **Full menu / 完整菜单** entry, skipping Explorer's third-party COM enumeration and full system-menu / HMENU construction — hence only about 20–24 ms for that lightweight screen. The full system menu is requested only after clicking that entry or Shift+right-click, and the post-click build wait is excluded from 24.20 / 22.36 ms; users who rely on system commands pay one extra click. Cold P50 is 32.4% below v0.2.4, and the warm max of **49.76 ms** is disclosed and retained (10/10 under 60 ms in both states). The 2026-12-20 main round collected no Windows classic or Nilesoft fast-first-screen data; a 2026-12-21 follow-up measured their standard menu first screen in the same scene (see section 0.4.1 of the performance report), but neither has a custom-first mode, so it is still **not an equivalent feature comparison**.
- **Internal stages and Cold #1 tail eliminated**: full-menu probe-to-visible P50 was **26.05 / 15.35 ms** cold/warm (v0.2.4: 32.48 / 18.37 ms); cold capture 10.04 ms (icons 9.66 ms), display 14.87 ms; warm capture 10.64 ms, display 3.75 ms. After WarmHost theme/DPI/DWM prewarm, v0.2.4's cold sample #1 outlier `internal_total_ms = 115.28 ms` (display 83.78 ms) fell to **25.83 ms** (display 15.31 ms, **−77.6%**); slow samples stay in the raw data and are never removed.
- **Background idle residency and v0.2.4 comparison**: median of 10 private-memory/handle readings before the first click, Arem runtime process only, **0 graphics DLLs** in every idle state. Custom-first away from Explorer measured **2.23–2.27 MiB / 185 handles**, about 25% / 55 handles below v0.2.4's 3.01 MiB / 240 handles; full-menu idle was 2.16 MiB / 180 handles (v0.2.4: 2.02 MiB / 195 handles). Post-close runtime was 4.88 / 5.53 MiB for the full menu and 3.62 / 3.92 MiB for custom-first.
- **Limits and claims**: we do **not** claim full system menu cold `< 150 ms` (552.41 ms measured; stock Windows classic already takes 546.58 ms on the same machine); only opt-in `custom_first_extensions` reaches 24.20 / 22.36 ms. Fresh configurations default to `native_renderer = "enabled"` since v0.2.4, and v0.2.5 / v0.2.6 / v0.2.7 keep that default while existing configurations keep their prior values. The full v0.2.4 (2026-12-19) measurements and D-01 (v0.2.2) archive remain in the [performance report](docs/performance.md).

![v0.2.5 latency: full system menu, custom-first and WarmHost Cold #1 improvement](docs/images/benchmark-v025-latency.svg)

![v0.2.5 internal stages, background idle residency, post-close memory and binary footprint](docs/images/benchmark-v025-residency.svg)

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
- Fresh configurations default to **Win32 native** since v0.2.4 (v0.2.5 / v0.2.6 / v0.2.7 keep the default; existing configs keep their renderer); Studio lets you switch between **GPUI**, **Win32 trial**, and **Win32 native** anytime. The native mode covers any local file, a single folder, local drives, folder/desktop blanks, local multi-selections, virtual folders, UNC network paths, local icon packs (SVG/PNG/ICO with light/dark variants and budgets), and alpha-preserving Acrylic / Mica / Transparent themes with opacity below 1.0, refreshing live when the system font changes via `WM_SETTINGCHANGE`. Under `enabled`, only active screen readers (plus non-local scenes in `trial_local_files`) still hand off to `--compat-server` automatically.
- The update script never checks on a schedule and contacts the official Releases only when you run it.
- **Manual updates in Studio** — **System Integration → Software Updates → Check for updates** is the only path that contacts GitHub Releases. Downloads are verified locally with SHA-256, an ECDSA P-256 update signature, and a PE check; installed builds upgrade silently in place and reopen Studio, while portable builds open the standard setup wizard. No background polling.

## Quick start

> The v0.2.7 installer, executables and DLL do not carry a Windows Authenticode certificate; each package includes a `.sha256` checksum and an ECDSA P-256 update signature (`.sha256.sig`). [Verify your download](https://xmtlzzz.github.io/Arem/?lang=en#verify) before running it.

Starting with v0.2.4, Studio and the portable updater automatically verify the ECDSA P-256 signature over the versioned filename and digest before installing an online update. Missing or invalid signatures stop the update. Update signatures are separate from Windows Authenticode. See the [release signing guide](docs/release-signing.md).

1. Download **`Arem-0.2.7-windows-x64-setup.exe` (recommended)** from [Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.7) and run it. The wizard registers the context-menu Hook, enables the classic menu, and configures sign-in startup by default. It installs per user under `%LOCALAPPDATA%\Programs\Arem` without a UAC prompt.
   Portable users can download `Arem-0.2.7-windows-x64.zip`, extract it to a permanent folder, and keep `arem-app.exe`, `arem-runtime.exe` and `arem_hook.dll` together.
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
