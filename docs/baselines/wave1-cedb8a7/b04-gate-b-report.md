# B-04 / Gate B 实机冷启动与回退验证报告

- Run ID: `b04-gate-b-20261214-060602`
- Git Commit: `4258b15` (`feat/wave1-roadmap`)
- Captured (UTC): `2026-12-14T06:08:59.9687561Z`
- 对照基线：同机隔离 Explorer + `minimal-equivalent.toml`，交替采集 GPUI (`native_renderer = off`) vs Win32 原生试用 (`native_renderer = trial_local_files`)
- **冷 Explorer + 冷托盘 内部 P50 降幅**: `86.51%`（GPUI `207.74 ms` → Win32 `28.02 ms`，门槛 ≥ 20%）
- **热 Explorer + 回收托盘 内部 P50 降幅**: `86.54%`（GPUI `214.59 ms` → Win32 `28.88 ms`，门槛 ≥ 20%）
- **冷态外部像素变化 P50 降幅**: 冷 Explorer `25.68%`（`690.52 ms` → `513.17 ms`）；回收托盘 `51.66%`（`362.78 ms` → `175.38 ms`）
- **热复用 30/30 通过**: `True` · **本地文件夹试用验证**: `True` · **非 TXT 展示前 GPUI 回退验证**: `True` · **Win32 路径零 GPUI 运行时启动**: `True`
- **注（单 EXE 静态导入说明）**：当前 B-04 仍为单 EXE（未进入 Wave 4 二进制拆分），`d3d11/dcomp/dwrite/dxgi` 在进程启动即因 PE 导入表映射，但 Win32 路径全程**从未启动 GPUI 图形栈**（`startup_launch_ms = null`、`gpui_displays = 0`、托盘私有内存仅约 5.5 MiB vs GPUI 94 MiB）；彻底剥离静态导入属于 Wave 4 `C-02` 目标。
- **千次开关句柄泄漏压测**: 离线自动化单测 `thousand_open_close_cycles_leak_zero_gdi_and_user_handles` 已通过（GDI/USER/内核句柄零持续增长）
- **Gate B 结论**: **GO（全部达标，可进入 Wave 4 常驻运行时与 Studio 解耦）**

## 1. 分场景 P50 / P95 对照（毫秒）

| Group | Valid/Total | Popup Class | Internal P50 / P95 (ms) | Capture / Model / Display P50 (ms) | External Pixel P50 / P95 (ms) | Tray Private P50 (KiB) |
| :--- | :---: | :--- | :---: | :---: | :---: | :---: |
| `cold_explorer_cold_tray:gpui` | 15/15 | `Zed::Window` | 207.74 / 223.32 | 13.54 / 0.43 / 36.21 | 690.52 / 776.69 | 96196 |
| `cold_explorer_cold_tray:win32` | 13/15 | `AremNativePopupWindow` | 28.02 / 34.38 | 10.42 / 0.51 / 16.55 | 513.17 / 587 | 3580 |
| `warm_explorer_recycled_tray:gpui` | 15/15 | `Zed::Window` | 214.59 / 247.03 | 15.18 / 0.43 / 37.13 | 362.78 / 661.29 | 96064 |
| `warm_explorer_recycled_tray:win32` | 15/15 | `AremNativePopupWindow` | 28.88 / 32.14 | 11.38 / 0.51 / 16.07 | 175.38 / 187.86 | 3640 |
| `warm_reuse:gpui` | 30/30 | `Zed::Window` | 14.78 / 17.02 | 12.14 / 0.29 / 1.63 | 159.77 / 163.72 | 76956 |
| `warm_reuse:win32` | 30/30 | `AremNativePopupWindow` | 23.12 / 25.04 | 12.35 / 0.29 / 9.78 | 163.12 / 176.22 | 3716 |
| `folder_trial:win32` | 5/5 | `AremNativePopupWindow` | 24 / 31.88 | 13.6 / 0.09 / 9.44 | 101.03 / 143.7 | 3704 |
| `fallback_non_txt:win32_fallback_gpui` | 3/3 | `Zed::Window` | 15.21 / 221.09 | 12.43 / 0.3 / 1.8 | 160.47 / 345.15 | 95432 |
| `daily_recycled_tray:win32` | 3/3 | `AremNativePopupWindow` | 29.44 / 30.44 | 11.48 / 0.65 / 16.59 | 176.53 / 177.52 | 4400 |

## 2. 托盘内存、句柄与图形模块加载审计（30 次连开）

| Renderer | Headless Start (KiB / Handles) | After 1st Open (KiB / Handles) | After 30 Opens (KiB / Handles) | Loaded GPU/DX DLLs After 30 Opens |
| :--- | :---: | :---: | :---: | :--- |
| `gpui` | 2956 / 186 | 96108 / 600 | 76104 / 604 | `d3d11.dll, dcomp.dll, dwrite.dll, dxgi.dll` |
| `win32` | 2952 / 186 | 3620 / 206 | 3836 / 208 | `d3d11.dll, dcomp.dll, dwrite.dll, dxgi.dll` |
