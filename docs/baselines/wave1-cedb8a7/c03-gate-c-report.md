# Wave 4 / Gate C 轻量常驻运行时与便携包验收报告

- Run ID: `c03-gate-c-20261214-072603`
- Git Commit: `ad6aa90` (`feat/wave1-roadmap`)
- Captured (UTC): `2026-12-14T07:26:26.2672667Z`

## 1. Gate C 逐项达标清单

| 指标 | 目标门槛 | 实测结果 | 判定 |
| :--- | :--- | :--- | :---: |
| 冷态托盘私有内存 P50 | ≤ 5 MiB | **1.965 MiB**（`2012 KiB`，连开 15 次后 `3.164 MiB` / `186 handles`） | **PASS** |
| 原生路径运行时加载模块 | 零 GPUI / DirectX DLL | 实际加载 `33` 个模块，图形栈模块 = **0**（零 `d3d11/dxgi/d2d1/dwrite/dcomp/gdiplus/uiautomationcore`） | **PASS** |
| 确认式重载与损坏配置保底 | 成功确认，失败保旧并报原因 | 有效重载 `ok=true`；损坏 TOML 返回 `ok=false` + 错误原因且旧配置继续正常弹出 Win32 菜单 | **PASS** |
| 一次性远程检查器 | 按需捕获、取出即丢弃 | `ArmInspector` → 捕获 `39` 项 → `TakeInspectorSnapshot` 后二次取返回 `null` | **PASS** |
| 非试用场景按需兼容委托 | 展示前交由 `--compat-server` | `other.log` 自动拉起 `arem-app.exe --compat-server` 展示 `Zed::Window`（`643.02 ms`），且 `arem-runtime.exe` 仍保持零图形模块、`3.285 MiB` | **PASS** |
| 升级与任一失败原子回滚 | 三件套联合校验 + 全量回滚 | `test-portable-update.ps1` 全绿（legacy/单 EXE/三件套互转 + 注入 `arem-runtime.exe` 失败原子回滚） | **PASS** |
| 完整便携 ZIP 体积 | 目标 ≤ 7 MiB（超标须如实评估） | 标准包 **`8.084 MiB`**（`dist\`）；精简包 **`7.855 MiB`**（`dist-lean\`）；常用路径 `arem-runtime + hook` 仅 `1.363 MiB` 压缩 / `3.352 MiB` 原始；单 EXE 精简包估算 `6.722 MiB` | **NOTE (+0.855 MiB)** |

## 2. 体积分项报告（防止把成本转移给 Studio）

| 打包变体 | 输出目录（独立防覆盖） | 常用路径（runtime + hook，原始 / 压缩） | Studio/兼容端（arem-app，原始 / 压缩） | 完整 ZIP 体积 |
| :--- | :--- | :---: | :---: | :---: |
| 标准三件套 | `dist\` | 3.352 MiB / 1.363 MiB | 18.111 MiB / 6.71 MiB | **8.084 MiB** |
| 精简三件套（裁 exr/tiff） | `dist-lean\` | 3.352 MiB / 1.363 MiB | 17.35 MiB / 6.481 MiB | **7.855 MiB** |

## 3. 独立 `arem-runtime.exe` 实机 TXT 菜单性能与内存快照

- 本地 TXT 连续 `15` 次打开：有效 `15/15`，内部 P50/P95 = **`24.81 / 35.42 ms`**，外部像素 P50/P95 = **`179.3 / 552.05 ms`**
- 托盘内存演进：冷启动 P50 `1.965 MiB`（`161` handles）→ 首开 `2.422 MiB`（`186` handles）→ 15 次连开 `3.164 MiB`（`186` handles）→ 兼容委托后 `3.285 MiB`（`192` handles）
