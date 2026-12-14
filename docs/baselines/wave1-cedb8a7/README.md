# A-01 / A-02 真实基线固化与采数方案（基线 `cedb8a7`）

本目录沉淀路线图 **A-01**（基线锁定与环境核验）交付物，以及 **A-02**（三态实机基线采数）的标准执行清单。

## 1. 目录清单

- [`environment-manifest.md`](./environment-manifest.md) / [`environment-manifest.json`](./environment-manifest.json)：由 [`scripts/capture-baseline-env.ps1`](../../../scripts/capture-baseline-env.ps1) 生成的匿名环境表、二进制 SHA-256 散列、`explorer.exe` 实载模块与 `HKCU` 扩展注册状态。
- [`minimal-equivalent.toml`](./minimal-equivalent.toml)：最小等价功能基准配置（2 条常用自定义项 + 6 项快捷栏 + 键入搜索 + 深色 Fluent；不含外部图标包或动态目录扫描）。校验命令：`arem-app.exe --check-config docs/baselines/wave1-cedb8a7/minimal-equivalent.toml`。
- [`a02-samples-template.csv`](./a02-samples-template.csv)：`A-02` 原始单次样本记录表头（同时包含外部像素观测、内部 `--menu-timings` 分段、A-03 图标采集计数、内存增量与无效样本原因）。

## 2. 本次 A-01 核验发现的关键前置项

运行只读采集后发现一项必须先对齐再进入 `A-02` 的环境差异：

- 当前运行中的托盘为 `%USERPROFILE%\Desktop\code\Arem\target\dist\arem-app.exe`，但 `explorer.exe` 实际加载的 Hook 为 `%USERPROFILE%\Desktop\code\Arem\target\debug\arem_hook.dll`（`dist` EXE 与 `debug` DLL 混用）。
- **进入 `A-02` 实机采数前**，需先用同一份 `dist` 构建重新注册 `arem_hook.dll` 并重启独立测试用 Explorer（同时备份注册表），再重跑一次 `capture-baseline-env.ps1` 核对 `explorer.exe` 加载路径与散列完全一致。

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
