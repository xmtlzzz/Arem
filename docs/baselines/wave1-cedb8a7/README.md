# A-01 / A-02 真实基线固化与采数方案（基线 `cedb8a7`）

本目录沉淀路线图 **A-01**（基线锁定与环境核验）交付物，以及 **A-02**（三态实机基线采数）的标准执行清单。

## 1. 目录清单

- [`environment-manifest.md`](./environment-manifest.md) / [`environment-manifest.json`](./environment-manifest.json)：由 [`scripts/capture-baseline-env.ps1`](../../../scripts/capture-baseline-env.ps1) 生成的匿名环境表、二进制 SHA-256 散列、`explorer.exe` 实载模块与 `HKCU` 扩展注册状态。
- [`minimal-equivalent.toml`](./minimal-equivalent.toml)：最小等价功能基准配置（2 条常用自定义项 + 6 项快捷栏 + 键入搜索 + 深色 Fluent；不含外部图标包或动态目录扫描）。校验命令：`arem-app.exe --check-config docs/baselines/wave1-cedb8a7/minimal-equivalent.toml`。
- [`a02-samples-template.csv`](./a02-samples-template.csv)：`A-02` 原始单次样本记录表头。
- [`a02-samples.csv`](./a02-samples.csv)：`A-02` 完整 210 条匿名实机原始样本（`210/210` 有效、零超时/零回退/零崩溃）。
- [`a02-report.md`](./a02-report.md) / [`a02-report.json`](./a02-report.json)：由 [`scripts/run-a02-baseline.ps1`](../../../scripts/run-a02-baseline.ps1) 生成的三态 P50/P95 汇总、四时间点内存与句柄、自动闲置回收实测与模块 SHA-256 隔离核验。
- [`a04-gate-a-report.md`](./a04-gate-a-report.md) / [`a04-gate-a-report.json`](./a04-gate-a-report.json)：由 [`scripts/run-a04-gate-a.ps1`](../../../scripts/run-a04-gate-a.ps1) 生成的 **A-04 Gate A** 对照报告（`off` / `observe_only` / `enabled` 各 30 轮交替热态样本；图标耗时 P50 从 `11.22 ms` 降至 `9.59 ms`，降幅 **`14.53% < 20%`**，主要原因为本机 17 个有效转换图标均为第三方应用图标，按 Gate A 止损规则保持默认 `icon_skip_mode = "off"`）。

## 2. 本次 A-01 / A-02 关键发现

- **A-01 发现并由 A-02 隔离对齐**：日常运行态存在 `target\dist\arem-app.exe` 与 `target\debug\arem_hook.dll` 混用；`A-02` 全程采用同一份 `dist` 构建（`arem_hook.dll` SHA-256 `8dc38bbc7475...`）在独立 `explorer.exe /separate` 进程中隔离运行（绕过第三方文件管理器 `Folder\shell\open\command` 接管，绝不终止桌面壳进程），并按进程核验零混载。
- **A-02 核心量化结论**（详见 [`a02-report.md`](./a02-report.md)）：
  - **外部像素变化 P50 / P95（ms）**：
    - `cold_explorer_cold_tray`（n=15 交替）：Windows 原生 `536.86 / 549.33`，Arem `daily` `706.65 / 731.25`，Arem `minimal` `723.70 / 770.03`，Nilesoft `1.9.18` `725.31 / 740.61`。
    - `warm_explorer_recycled_tray`（n=15 交替）：Arem `daily` `319.63 / 334.07`，Arem `minimal` `332.00 / 363.02`。
    - `warm_reuse`（n=30）：Windows 原生 `145.89 / 161.13`，Arem `daily` `145.66 / 160.90`，Arem `minimal` `145.58 / 157.54`，Nilesoft `1.9.18` `194.15 / 206.43`。
  - **内部耗时归因**：冷态内部 `probe->visible` P50 为 `195.38 ms`（其中 GPUI 图形启动占 `140–153 ms` + 建窗约 `30 ms`）；热态复用内部 P50 仅 `12.20 ms`（其中图标转换 `9.86 ms`，占 `81%`，`17/31` 项，`34.5 KiB`）。
  - **四时间点内存与自动回收**：无头冷托盘 `3,332 KiB`（`3.25 MiB`）→ 首次弹窗 `96,576 KiB` → 连开 30 次 `76,576 KiB` → `82.5 s` 自然闲置交接后回落至 `3,340 KiB`（`228` 句柄）。

## 3. A-02 实机采数标准步骤（待单独确认后执行）

1. **备份注册表与环境快照**（零破坏前提）：
   ```powershell
   ./scripts/capture-baseline-env.ps1 `
     -BuildDir target\dist `
     -BackupRegistryDir "$env:TEMP\arem-a02-reg-backup" `
     -OutJson docs/baselines/wave1-cedb8a7/environment-manifest.json `
     -OutMarkdown docs/baselines/wave1-cedb8a7/environment-manifest.md
   ```
2. **两套配置分表采样**：
   - `daily`：复刻本机日常配置（`%APPDATA%\Arem\config.toml`）。
   - `minimal`：切换到 [`minimal-equivalent.toml`](./minimal-equivalent.toml)。
3. **固定目标与隔离进程**：
   - 在隔离目录创建单个本地 TXT 文件，固定显示器、DPI 与鼠标坐标，确保每个测试进程只加载一套扩展（Arem / Nilesoft `1.9.18` / Windows 原生菜单三组分开），先通过 `capture-baseline-env.ps1` 核验加载模块路径。
4. **三态交替样本量**：
   - `cold_explorer_cold_tray`（新 Explorer + 新托盘）：每款 ≥ 15 次，交替先后顺序。
   - `warm_explorer_recycled_tray`（已启动 Explorer + 托盘刚空闲回收）：每款 ≥ 15 次。
   - `warm_reuse`（已有窗口复用）：每款 ≥ 30 次。
5. **同时采集外部观测、内部耗时与资源增量**：
   - 外部观察：通过 `arem-win` 的 `menu_latency` 示例以松开右键为起点记录 `window_hit_ms`、`pixel_change_ms` 及遮挡/焦点切换/反向展开/超时/崩溃等无效原因。
   - 进程内部：在空闲交接前运行 `./arem-app.exe --menu-timings` 导出 `probe`/`capture`/`init`/`icons`（含 A-03 候选/转换/失败/超预算/字节数）/`queue`/`model`/`window`。
   - 内存与句柄：记录启动、首次、连开、回收后四个时间点的托盘私有内存与 Explorer 同配置增量。
6. **统计规则与恢复**：
   - 输出各组有效数、失败数、P50、P95，**绝不把可能重叠的首屏采集与图形启动分位数直接相加**。
   - 采数结束后恢复注册表备份并重新执行 `capture-baseline-env.ps1` 核验还原一致。
