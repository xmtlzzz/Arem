# Arem 性能基准报告：v0.2.4 实测与 D-01 历史归档

> 本文包含两部分：先给出 **2026-12-19 Arem v0.2.4（`9e0a8a6`）** 最新单机三方实测，再**完整保留** 2026-12-14 Arem 0.2.2 D-01 历史归档章节。所有数字只复述对应原始报告与原始样本，不补点、不剔除慢样本、不把内部耗时冒充实机体感。P50 / P95 均为**有效样本**的统计值。

## 0. v0.2.4 实测速览（2026-12-19）

| 维度 | 实测（P50，单机） | 说明 |
| :--- | :--- | :--- |
| 完整系统菜单冷启动（n=10） | **Arem 595.59 ms** · Windows 经典 **593.79 ms** · Nilesoft `1.9.18` **798.53 ms** | 松键→像素变化；Arem 与原生仅差 +1.80 ms，10 轮交错中 Arem 6 轮更快 |
| 完整系统菜单热启动（n=10） | **Arem 181.66 ms** · Windows 经典 **191.03 ms** · Nilesoft **226.24 ms** | 同窗口预热后连续右键；Arem 比原生低 9.37 ms（约 4.9%） |
| 自定义优先（`custom_first_extensions`，n=10） | 冷启动 **35.79 ms** · 热启动 **21.44 ms** | 仅 Arem 测得；先展示轻量自定义菜单，按需展开完整系统菜单 |
| 后台空闲常驻（首次点击前 10 次读数中位数） | 完整菜单 **2.02 MiB / 195 句柄**；自定义优先 **3.01 MiB / 240 句柄** | 运行时进程私有内存；自定义优先空闲多约 0.99 MiB |

一句话：**完整系统菜单冷启动与 Windows 经典菜单基本持平（595.59 vs 593.79 ms），热启动低约 9.37 ms，快于 Nilesoft；自定义优先把首帧降到 35.79 / 21.44 ms，但它先展示的是轻量自定义菜单而非完整菜单，且常驻多约 0.99 MiB / 45 句柄。绝不宣称完整菜单冷启动 < 150 ms。**

### 0.1 测试环境与口径

- **版本与提交**：Arem v0.2.4 正式便携包，对应提交 `9e0a8a6`；Nilesoft Shell `1.9.18`（本机安装版）；对照组为 Windows 11 经典菜单，未测试 Windows 11 紧凑菜单。启用 Win32 原生渲染器（`native_renderer = "enabled"`），基准配置 `minimal-equivalent.toml`。
- **机器**：Windows 11 专业版 Build `26200`；AMD Ryzen 7 9700X（8 核 16 线程）；NVIDIA GeForce RTX 5070 / AMD Radeon Graphics；3840 × 2160 @ 160 Hz；系统可见内存 47.1 GiB；Predator SSD GM7 1TB。测试日期 `2026-12-19`。
- **场景**：临时目录中单个本地 `TXT` 文件单选；不重启桌面，不屏蔽本机第三方扩展。三款标准组各抽查 1 次均有相同的 9 个已知第三方模块；Windows 组不加载 Arem 与 Nilesoft DLL。部分 Nilesoft 弹窗与 Windows 使用相同窗口类，不能仅凭窗口类确认每次渲染来源。
- **采样**：`pixel_change_ms` 从松开右键计到检测到菜单范围内目标像素变化，不含指针移回后停留的 400 ms；它不能衡量菜单完全绘制或每个命令可操作的时间。每组冷开 n=10（每轮新建 Explorer 进程、Arem 运行时已就绪，三款按轮次轮换顺序），热开 n=10（同窗口先预热 1 次，再采集 10 次；按产品分组，不按序号视作同期配对）。共 80 次计入结果（60 次标准组 + 20 次自定义优先），全部 `valid`。P50 为排序后第 5、6 项均值，P95 采用最近秩法（n=10 时即最大值）；各指标独立计算，舍入后取差可能相差 0.01 ms。
- **内存口径**：`tray_private_kib` 是菜单关闭后 Arem 运行时的进程私有内存，不含 Explorer 与 Studio；`idle.json` 为首次点击前的 10 次私有内存读数。`explorer_cpu_ms` 是隔离 Explorer 进程 CPU 时间，包含 `owner_thread_cpu_ms` 但不含独立 Arem 进程，不能与线程 CPU 相加。1 MiB = 1024 KiB。

### 0.2 完整系统菜单三方实测

| 状态 | 产品 | 最小值 | P50 | P95（=最大值） | 窗口命中 P50 | Explorer 进程 CPU P50 | 线程 CPU P50 |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| **冷开 n=10** | **Arem v0.2.4** | 563.31 | **595.59** | 718.00 | 582.70 | 625.00 | 187.50 |
| | Windows 11 经典 | 565.31 | **593.79** | 736.12 | 588.96 | 625.00 | 210.94 |
| | Nilesoft Shell 1.9.18 | 772.94 | **798.53** | 876.99 | 792.87 | 796.88 | 398.44 |
| **热开 n=10** | **Arem v0.2.4** | 171.99 | **181.66** | 206.90 | 170.56 | 164.06 | 78.13 |
| | Windows 11 经典 | 174.98 | **191.03** | 194.05 | 171.42 | 171.88 | 85.94 |
| | Nilesoft Shell 1.9.18 | 222.53 | **226.24** | 249.93 | 217.82 | 218.75 | 125.00 |

单位：ms；冷/热每组每款 n=10。

- **冷开**：Arem 与 Windows 经典只差 **+1.80 ms**（约 0.3%）；10 轮交错中 Arem 有 6 轮更快，差距方向并不固定，不能认定某一方稳定领先。Arem 比 Nilesoft 低约 25.4%（202.94 ms），10 轮冷开均更快。
- **热开**：Arem 比 Windows 经典低 **9.37 ms**（约 4.9%），但 Arem 最慢一次 206.90 ms 高于 Windows 的 194.05 ms；Nilesoft 比 Arem 高约 19.7%、比 Windows 高约 18.4%。每组仅 10 次，未做离散度或显著性检验，只作本机实测描述，不称“显著更快”。
- **Explorer 进程 CPU**：冷开 Arem 与 Windows 同为 625.00 ms，Nilesoft 796.88 ms；热开 164.06 / 171.88 / 218.75 ms。它只代表隔离 Explorer 进程，包含线程耗时但不能相加成三款总 CPU；本轮没有同口径竞品私有内存数据，不作跨产品内存排名。

### 0.3 自定义优先模式与权衡

在相同单本地 TXT 场景下单独测试 Arem 的 `custom_first_extensions`（启用自定义菜单优先，完整菜单需另行展开）：

| 状态 | 有效次数 | 最小值 | P50 | P95（=最大值） | 低于 60 ms |
| :--- | :---: | ---: | ---: | ---: | :---: |
| 冷开 | 10/10 | 25.00 | **35.79** | 40.18 | 10/10 |
| 热开 | 10/10 | 19.73 | **21.44** | 23.44 | 10/10 |

- 自定义优先冷/热 P50 约为 Arem 完整系统菜单冷/热的 6% / 12%，说明快速首屏路径确有价值；但本轮没有 Windows 经典或 Nilesoft 的快速首屏数据，**不能横向比较**。
- **功能与等待的权衡**：识别到命中文件时，Arem 先显示匹配的自定义命令和「完整菜单」入口；只有点击「完整菜单」（或按 Shift 右键）才请求 Explorer 构建系统及第三方命令。点击后的等待与完整菜单构建未计入 35.79 / 21.44 ms。常用系统操作的用户需要多一次点击，首屏展示内容与完整菜单不同。
- **资源权衡**：自定义优先并非零额外常驻：首次点击前 10 次空闲私有内存中位数为 **3.01 MiB**（完整菜单 **2.02 MiB**），多约 **0.99 MiB**；热开句柄中位数为 **240**（完整菜单 **195**），多 45 个。报告给出的菜单关闭后私有内存中位数：完整菜单冷/热开 4.76 / 5.30 MiB，自定义优先 3.56 / 3.74 MiB；两种模式工作内容与资源释放时机不同，不能只看单一读数。频繁复制路径、打开终端等以自定义命令为主的用户可只对常用类型启用；主要依赖第三方扩展或希望保持更低常驻开销时保留完整菜单更合适。

### 0.4 Arem 内部阶段与首样本长尾

Arem 内部时间如下（各列独立求中位数，采集与显示已包含在内部总耗时中，不能直接相加）：

| 阶段 | 冷开 P50（ms） | 热开 P50（ms） |
| :--- | ---: | ---: |
| 松键至 Shell 初始化（估算） | 151.58 | 41.05 |
| 查询菜单后至 Arem 开始采集 | 400.68 | 108.73 |
| **Arem 内部总耗时** | **32.48** | **18.37** |
| 其中 · 采集 | 11.55 | 12.59 |
| 其中 · 显示 | 19.09 | 4.74 |

- 冷开主要等待发生在 Arem 开始采集之前；查询后的间隔包含系统及第三方扩展活动，不能归因于某个应用。
- **首样本冷启动长尾（如实披露）**：冷开第 1 次样本 `internal_total_ms = 115.28 ms`，其中 `capture = 28.88 ms`、`icons = 28.43 ms`、`display = 83.78 ms`，该次采样句柄数 `199`；其余 9 个冷开样本 `internal_total_ms` 为 `27.71–32.76 ms`（句柄数 193）。首次图标采集与窗口初始化值得继续排查；本文不剔除该慢样本，也不以它代表中位数。
- 轻量化方向：继续减少点击路径上的 Shell 查询、初始化与重复枚举，将图标/扩展按需加载并预热首次调用，保持钩子短小，把非必需工作移出关键路径，同时持续控制 Explorer CPU 与常驻资源。

### 0.5 诚实边界与默认行为（v0.2.4）

1. **不能宣称完整系统菜单冷启动 < 150 ms。** 2026-12-19 实测 Arem 完整菜单冷启动 P50 **595.59 ms**，Windows 经典本身 **593.79 ms**；热开 **181.66 ms**。只有显式启用 `custom_first_extensions` 的**自定义优先首屏**才达到 35.79 ms（冷）/ 21.44 ms（热），且它先展示的不是完整菜单。
2. **单机、小样本。** 单块 4K 160 Hz 屏幕、单组 9 个第三方扩展、单文件 TXT、每组 n=10；未做显著性检验，不能外推到其他机器、扩展组合、多选、网络盘或首次开机。部分 Nilesoft 弹窗沿用系统窗口类，渲染来源存在不确定性。
3. **默认渲染器已更新。** v0.2.4 全新安装（没有 `config.toml`）默认启用 Win32 原生渲染器 `native_renderer = "enabled"`；已有配置保持原有值兼容，省略 `native_renderer` 的旧文件仍按原 GPUI/off 语义处理，不会静默改写。
4. **自定义优先是可选模式。** 默认不启用任何扩展名/文件组；在 Studio → 系统集成 → 文件菜单加速可图形化勾选 `:documents` / `:images` / `:archives` / `:folders` / `:slow` 并填写自定义扩展名，或在 `[behavior]` 手写 `custom_first_extensions`。同时配置 `fast_menu_extensions` / `light_icon_extensions` 时需 Win32 原生渲染器且 `show_native_items = true`，命中 `custom_first_extensions` 的扩展名以自定义优先为准。
5. **原始数据**：本轮报告与逐次样本位于 `output/pdf/Arem-0.2.4-Performance/`（本地归档目录）；下文为完整保留的 2026-12-14 Arem 0.2.2 D-01 历史归档，其口径与默认值仅对应当时构建。

![v0.2.4 延迟实测：完整系统菜单三方对比与 Arem-only 自定义优先首屏 P50](images/benchmark-v024-latency.svg)

![v0.2.4 内部阶段耗时、后台空闲常驻与隔离 Explorer 进程 CPU](images/benchmark-v024-residency.svg)

---

# D-01 历史归档：Arem 0.2.2（2026-12-14）

> 数据归档：`docs/baselines/wave1-cedb8a7/` · 基准环境 `cedb8a7` · 终版候选 `b93f960` · 采数时间 2026-12-14（UTC）
>
> 以下完整保留 D-01 历史归档章节，仅对应 Arem 0.2.2 及其时默认值；本文只复述归档报告中的实测值，并仅做四则运算得到差额与百分比；不补点、不剔除慢样本、不把内部耗时冒充实机体感。所有 P50 / P95 均为**有效样本**的统计值。

![延迟对比](images/benchmark-latency.svg)

![内存与演进](images/benchmark-memory-evolution.svg)

## 0. 结论速览

| 维度 | 实测 | 判定 |
| :--- | :--- | :---: |
| **Layer 1 冷态**（新 Explorer + 新托盘，Probe → Visible） | P50 **31.93 ms** / P95 **39.08 ms**（15/15） | PASS（门槛 P50 < 150 ms、P95 ≤ 220 ms） |
| **Layer 1 热复用**（已有进程，连续 30 次） | P50 **17.42 ms** / P95 **19.27 ms**，其中 display **4.16 ms** | PASS（门槛 P50 ≤ 20 ms、P95 ≤ 35 ms） |
| **Layer 2 标准冷态**（松键 → 屏幕像素变化） | P50 **536.39 ms** / P95 **581.72 ms** | **未达对外宣称的 < 150 ms 线** |
| **Layer 2 标准热复用** | P50 **162.47 ms** / P95 **178.03 ms** | 比原生快 **0.82 ms**，比 Nilesoft 快 **48.20 ms** |
| **常驻托盘私有内存** | 冷态 P50 **1.98 MiB**，30 次连开后 **5.027 MiB**，0 GPU DLL | 冷态 PASS；热态峰值如实披露 |
| **稳定性** | 后台 **416** 项自动化测试通过；实机兼容 **20/20** | PASS |
| **候选包** | 精简 **7.993 MiB** / 标准 **8.228 MiB** | 高于 7.00 MiB 原目标，方案 A 已接受 |

一句话：**Arem 的内部链路已经进入几十毫秒级，标准场景的 Layer 2 冷态仍被 Windows/Explorer 的第三方 COM 初始化成本主导；它紧贴原生、稳定快于 Nilesoft，但不能宣称“首次右键 < 150 ms”。**

---

## 1. 测试环境与二进制指纹

### 1.1 环境快照

以下字段来自 [`environment-manifest.md`](baselines/wave1-cedb8a7/environment-manifest.md) / [`.json`](baselines/wave1-cedb8a7/environment-manifest.json)：

| 项目 | 实测 |
| :--- | :--- |
| 采集时间（UTC） | `2026-12-14T03:35:40.3144643Z` |
| Git 基线 | `cedb8a7`（分支 `feat/wave1-roadmap`） |
| 操作系统 | Microsoft Windows 11 专业版，Version `10.0.26200`，Build `26200`，64 位 |
| 系统 DPI | `144`（`150%`） |
| 主显示器 | `3840x2160`，工作区 `3840x2088` |
| Win11 Classic Menu HKCU 键 | `True` |
| 本地配置 | `config.toml` 22,711 B；`items=10`、`native_rules=6`、`quick_actions=6`、`imports=0` |

显示与 GPU 栈（同一份清单，按原顺序）：

| 设备 | 驱动版本 | 驱动日期 |
| :--- | :--- | :--- |
| OrayIddDriver Device | `17.50.19.949` | 2025-06-11 |
| GameViewer Virtual Display Adapter | `15.6.5.199` | 2026-02-28 |
| NVIDIA GeForce RTX 5070 | `32.0.16.1714` | 2026-09-17 |
| AMD Radeon(TM) Graphics | `32.0.13036.4` | 2025-02-25 |

> 归档清单没有记录 CPU 型号与内存容量，本文不补填。所有延迟结论只对应这台机器、这块 4K 150% DPI 屏幕和这组第三方扩展。

### 1.2 二进制 SHA-256 指纹

| 构建产物 | 路径 | 字节数 | SHA-256 |
| :--- | :--- | ---: | :--- |
| `arem-app.exe` | `target\dist\arem-app.exe` | 22,614,528 | `df62b4e58fb2403ddfc2710722c95af6aff52f2f6469374f76e200197ab95cad` |
| `arem_hook.dll` | `target\dist\arem_hook.dll` | 452,608 | `339c3e93fc24cc5769f776cc47751b9ae108f3a0290af6f044ce9bf48efb51ea` |
| `arem-app.exe`（运行中，PID 29344） | 同上 | 22,614,528 | `df62b4e5…95cad` |
| Nilesoft `shell.dll` | `C:\Program Files\Nilesoft Shell\shell.dll` | 1,916,928 | `6df6d0b9ee39f941ef064ab4054ab7e5bb2c279bff79c7486322f8e682b06f4d` |
| Nilesoft `shell.exe` | `C:\Program Files\Nilesoft Shell\shell.exe` | 273,408 | `548fb2007054b9cf5e90d407c366f048e041f606a023f552d0c99d20ff3fa7a6` |

补充指纹与口径说明：

- **A-02 对齐 Hook**：`arem_hook.dll` SHA-256 为 `8dc38bbc74753fe8508d4abd2b2f497e56e6fb195428818772a76c70628bb0ab`。它和 A-01 清单里的 `339c3e93…` 不是同一构建，本文不把两者混为一次采样。
- **A-01 现场发现**：清单采集时 Explorer（PID 12480，private `309,948 KiB`，handles `5,211`）加载的是 `target\debug\arem_hook.dll`。A-02 随后改用同一份 `dist` 构建，并在独立 `explorer.exe /separate` 进程中按模块核验，避免 debug/dist 混载。
- **终版候选**：D-01 运行于 `8bf761c`（Run `d01-retest-20261214-085723`，UTC `2026-12-14T09:03:47Z`）；D-02 运行于 `b93f960`（Run `d02-compat-20261214-121005`，UTC `2026-12-14T12:10:46Z`）。

---

## 2. 双层方法论：Layer 1 与 Layer 2

### 2.1 两个计时口径

| 口径 | 起点 → 终点 | 包含内容 | 用途 |
| :--- | :--- | :--- | :--- |
| **Layer 1 · Internal (Probe → Visible)** | Hook/服务收到探测请求 → 原生弹窗完成可见绘制 | 采集 `capture`、排队 `queue`、模型 `model`、显示 `display` | 评价 Arem 自身链路；门槛按内部值验收 |
| **Layer 2 · External (Mouse-Up → Pixel Change)** | 松开右键 → 屏幕像素实际变化 | Explorer 菜单构建、第三方 COM 扩展初始化、IPC、窗口显示、桌面合成 | 评价用户体感；不与 Layer 1 相加或互相替代 |

Layer 1 的四个子阶段来自进程内部时间戳；Layer 2 由外部屏幕采样得到。归档报告明确要求：**不将可能重叠的采集段与图形启动段分位数直接相加**。因此本文只列分位数，不用 `capture + queue + model + display` 反推总耗时。

### 2.2 采样与有效性

- **隔离 Explorer**：每个产品使用独立的 `explorer.exe /separate` 进程；严禁关闭桌面 Shell。三款产品交替轮转，避免“同一时段系统负载”只落在某一款上。
- **对照方式**：标准场景保留本机 9 个第三方 COM 扩展；无第三方 COM 对照只临时屏蔽 HKCU 下 `ContextMenuHandlers`（Bandizip / WPS / Qing / OneDrive / CloudMusic / 火绒 / 百度网盘 / 夸克），不改 HKLM，静态 `*\shell` 动词保持原样。
- **固定目标**：隔离目录中的单个本地 `sample.txt`；固定显示器、DPI 与鼠标坐标。
- **全样本保留**：**绝不剔除慢样本**。P50 / P95 / Min / Max 都基于全部有效样本。
- **有效性**：D-01 共 **239/240** 个有效样本；唯一无效样本是“无第三方 COM · 冷态 · Arem”中的 1 个 `occluded`（窗口被遮挡），该组因此为 **14/15**。其余组均为 15/15 或 30/30。
- **样本量**：标准冷态每组 15；标准热复用每组 30；标准“已启动 Explorer + 托盘刚回收”仅 Arem 15；无 COM 冷态 Native/Nilesoft 各 15、Arem 14；无 COM 热复用各 15。

> 遮挡样本没有被替换成“补测样本”，也没有从分母中删掉后宣称 15/15。表格中的 `14/15` 就是原始口径。

---

## 3. 标准场景：9 个第三方 COM 扩展

### 3.1 完整对照表（P50 / P95 / Min–Max / Delta）

本节全部为 **Layer 2 外部像素口径**（松开右键 → 屏幕像素变化），单位 **ms**；`Δ vs Native`、`Δ vs Nilesoft` 均为 P50 差额，负值表示 Arem 更快。Layer 1 的 `capture / queue / model / display` 见第 5 节，两者不能相加。

| 场景 | 产品 | 有效/总数 | P50 | P95 | Min–Max | Δ vs Native | Δ vs Nilesoft |
| :--- | :--- | :---: | ---: | ---: | :---: | ---: | ---: |
| **Cold**（新 Explorer + 新托盘） | Windows 11 Native | 15/15 | **518.32** | 551.49 | 500.73–551.49 | — | −207.32 |
| | **Arem 0.2.2 (`arem-runtime`)** | 15/15 | **536.39** | 581.72 | 502.37–581.72 | +18.07 | **−189.25** |
| | Nilesoft Shell 1.9.18 | 15/15 | **725.64** | 770.92 | 693.99–770.92 | +207.32 | — |
| **Recycled Tray**（已启动 Explorer + 托盘刚回收） | Windows 11 Native | 未采样 | — | — | — | — | — |
| | **Arem 0.2.2 (`arem-runtime`)** | 15/15 | **177.11** | 205.05 | 160.83–205.05 | — | — |
| | Nilesoft Shell 1.9.18 | 未采样 | — | — | — | — | — |
| **Warm Reuse**（连续 30 次） | Windows 11 Native | 30/30 | **163.29** | 179.44 | 158.76–192.21 | — | −47.38 |
| | **Arem 0.2.2 (`arem-runtime`)** | 30/30 | **162.47** | 178.03 | 148.00–191.54 | **−0.82** | **−48.20** |
| | Nilesoft Shell 1.9.18 | 30/30 | **210.67** | 225.94 | 191.56–272.73 | +47.38 | — |

### 3.2 如何读这张表

1. **冷态 Arem 比原生慢 18.07 ms，但比 Nilesoft 快 189.25 ms。** 这 18 ms 是同一台机器、同一组扩展下的外部体感差额；它不是 Layer 1 的 31.93 ms，也不能把两者相加。
2. **热复用 Arem 与原生基本重合**：162.47 ms vs 163.29 ms，Arem 快 0.82 ms；相对 Nilesoft 快 48.20 ms。P95 也处于同一量级（178.03 vs 179.44）。
3. **Recycled Tray 只采了 Arem**：D-01 没有在同状态下采 Native / Nilesoft，因此该行不能做跨产品差值。Arem 从 Cold 536.39 ms 降到 Recycled 177.11 ms，差额 −359.28 ms（−66.98%），这是同一产品跨状态对比，不是产品排名。
4. **Nilesoft 的尾部更宽**：Warm Reuse 的 Min–Max 为 191.56–272.73 ms，最大值明显高于 P95；归档仍保留该样本，不做截尾。

---

## 4. 无第三方 COM 对照：把系统底噪单独拿出来

### 4.1 对照表

仅屏蔽 HKCU 第三方 `ContextMenuHandlers`；其余条件不变。本节同样为 Layer 2 外部像素口径，单位 **ms**。

| 场景 | 产品 | 有效/总数 | P50 | P95 | Min–Max | Δ vs Native | Δ vs Nilesoft |
| :--- | :--- | :---: | ---: | ---: | :---: | ---: | ---: |
| **Cold** | Windows 11 Native | 15/15 | **410.36** | 443.08 | 379.46–443.08 | — | −182.83 |
| | **Arem 0.2.2 (`arem-runtime`)** | **14/15** | **412.71** | 491.69 | 406.24–491.69 | **+2.35** | **−180.48** |
| | Nilesoft Shell 1.9.18 | 15/15 | **593.19** | 632.73 | 567.66–632.73 | +182.83 | — |
| **Warm Reuse** | Windows 11 Native | 15/15 | **128.86** | 145.89 | 116.49–145.89 | — | −47.17 |
| | **Arem 0.2.2 (`arem-runtime`)** | 15/15 | **129.88** | 143.54 | 126.02–143.54 | **+1.02** | **−46.15** |
| | Nilesoft Shell 1.9.18 | 15/15 | **176.03** | 194.67 | 161.08–194.67 | +47.17 | — |

### 4.2 第三方 COM 税的定量拆分

“COM 税”= 标准场景 P50 − 同产品无 COM 对照 P50。它描述的是这组扩展在本机的增量成本，不是对单次调用的因果归因。

| 产品 | 冷态标准 | 冷态无 COM | **冷态 COM 税** | 热态标准 | 热态无 COM | **热态 COM 税** |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Windows 11 Native | 518.32 | 410.36 | **+107.96** | 163.29 | 128.86 | **+34.43** |
| Arem 0.2.2 | 536.39 | 412.71 | **+123.68** | 162.47 | 129.88 | **+32.59** |
| Nilesoft 1.9.18 | 725.64 | 593.19 | **+132.45** | 210.67 | 176.03 | **+34.64** |

归档结论可复述为：

- **冷态第三方 COM 税约 +108–132 ms**（107.96–132.45 ms），覆盖三款产品。
- **热态第三方 COM 税约 +33–35 ms**（32.59–34.64 ms）。
- 去掉 COM 后，Arem 与原生冷态只差 **+2.35 ms**，热态只差 **+1.02 ms**；这说明 Arem 的常驻链路几乎不额外放大系统底噪。
- Arem 的冷态 COM 税（123.68 ms）比原生（107.96 ms）高 15.72 ms，但标准场景总差额只有 +18.07 ms；两个数不能互相替代，因为分位数与各段并非线性可加。
- 在同样无 COM 的条件下，Nilesoft 仍比原生慢 **182.83 ms**（冷）/ **47.17 ms**（热），这是 Nilesoft 自身路径的成本，不应算到 Arem 或第三方扩展头上。

---

## 5. Layer 1 内部阶段：31.93 ms / 17.42 ms 由什么构成

### 5.1 阶段分位数

单位 **ms**；`model` 在本次菜单捕获中为 0.00，`internal P50/P95` 是进程内部端到端分位数，不等于四列直接相加。

| 状态 | 有效/总数 | capture P50 | queue P50 | model P50 | display P50 | **Internal P50 / P95** | Min–Max | 占 Layer 2 P50 |
| :--- | :---: | ---: | ---: | ---: | ---: | :---: | :---: | ---: |
| 标准 · 冷态 | 15/15 | 10.36 | 0.68 | 0.00 | 20.29 | **31.93 / 39.08** | 29.27–39.08 | **5.95%** |
| 标准 · 回收托盘 | 15/15 | 11.31 | 0.69 | 0.00 | 19.67 | **32.28 / 37.32** | 27.34–37.32 | **18.22%** |
| 标准 · 热复用 | 30/30 | 12.28 | 0.35 | 0.00 | 4.16 | **17.42 / 19.27** | 14.96–19.35 | **10.72%** |
| 无 COM · 冷态 | 14/15 | 7.93 | 0.68 | 0.00 | 20.20 | **29.10 / 33.05** | 27.00–33.05 | **7.05%** |
| 无 COM · 热复用 | 15/15 | 7.50 | 0.33 | 0.00 | 3.96 | **12.25 / 13.76** | 11.16–13.76 | **9.43%** |

**分位数不可加示例**：标准冷态 `10.36 + 0.68 + 0.00 + 20.29 = 31.33 ms`，而归档端到端 P50 是 **31.93 ms**；热复用 `12.28 + 0.35 + 0.00 + 4.16 = 16.79 ms`，端到端 P50 是 **17.42 ms**。差 0.60 / 0.63 ms 来自各阶段分位数独立计算，不是漏项，也不能据此反推某一段的“真实均值”。

### 5.2 为什么 Arem 能贴着 Native，却比 Nilesoft 快 189 ms

- **Arem 的内部链路很短**：冷态 31.93 ms，只占外部 536.39 ms 的 5.95%；热复用 17.42 ms，占 162.47 ms 的 10.72%。真正决定体感的是 Layer 2 中 Explorer/系统菜单与扩展初始化。
- **采集不是瓶颈**：标准冷态 capture 10.36 ms、queue 0.68 ms；热复用 capture 12.28 ms、queue 0.35 ms。队列与 IPC 量级与架构图标注的 `0.35–0.68 ms` 一致（a02 的请求传输估算 P50 为 0.35 ms，d01 的 queue P50 为 0.68 ms 冷 / 0.35 ms 热）。
- **显示段冷热差异明显**：冷态 display 20.29 ms，热复用降到 **4.16 ms**；这是 `WarmPopupHost` 复用隐藏 Acrylic 窗口后最直接的收益。
- **与原生对齐**：标准冷态 Arem 仅 +18.07 ms，无 COM 冷态 +2.35 ms；热复用 −0.82 ms，无 COM 热态 +1.02 ms。这些差额都在外部采样口径内，不能归因于 Layer 1 的 31.93 ms。
- **对 Nilesoft 的 189.25 ms（冷）/ 48.20 ms（热）优势发生在 Layer 2**：归档只有 Nilesoft 的外部像素值，没有它的内部阶段数据；因此本报告只说差额位于外部段，不再把 189 ms 拆成 Nilesoft 的 capture/model/display。

三段式拆分、IPC 箭头与 Studio/兼容端的按需关系见 [architecture-split.svg](images/architecture-split.svg)。

---

## 6. 内存、句柄、Explorer 增量与包体积

### 6.1 常驻内存演进

`MiB` 除特别注明外按 `1 MiB = 1,024 KiB` 计算。

| 阶段 | 私有内存原始值 | 展示值 | Handles | 图形 DLL | 来源 |
| :--- | ---: | ---: | ---: | :---: | :--- |
| Arem 0.2.1 / GPUI · 首次弹窗 | 96,576 KiB | **96.58**（十进制展示口径；二进制 94.31 MiB） | 599 | **4**（`d3d11` / `dcomp` / `dwrite` / `dxgi`） | a02 / b04 |
| Arem 0.2.2 · 首次打开后 | 4,680 KiB | **4.57 MiB** | 193 | **0** | d01 |
| Arem 0.2.2 · 30 次热复用后 | 5,148 KiB | **5.027 MiB** | 195 | **0** | d01 |
| Arem 0.2.2 · 空闲托盘 P50 | 2,028 KiB | **1.98 MiB** | —（冷启动快照 161） | **0** | d01 / c03 |
| Arem 0.2.2 · 兼容委托后 | 3,364 KiB | **3.285 MiB** | 192 | **0** | c03 |

冷启动 5 个样本：`2028 / 2004 / 2036 / 2008 / 2052 KiB`，P50 为 2,028 KiB。

相对 GPUI 首次弹窗的 96.58 口径：

- 空闲 1.98 MiB → 降幅 **97.9%**。
- 30 次热复用峰值 5.027 MiB → 降幅 **94.8%**。
- 归档 D-02 的公开表述是 **94.8%–97.9%**，与上表一致。

> **口径说明**：0.2.1 的原始记录是 **96,576 KiB**。图表与本节沿用归档材料常用的 `96.58` 数值；若按严格的 `1,024 KiB = 1 MiB` 换算，它是 **94.31 MiB**。0.2.2 的 4.57 / 5.027 / 1.98 均按 1,024 换算。这个差异不影响“约 95%–98% 降幅”的结论，但读者不应把 96.58 与 94.31 当成两个不同样本。

### 6.2 句柄与泄漏

- `arem-win` 的 **1,000 次完整建毁循环**通过 GDI / USER / 内核句柄零持续增长测试。
- **200 次 `WarmPopupHost` 复用循环**同样零泄漏；Wave 6 另修复了 `PostQuitMessage` → `WM_NULL` 的隐藏窗口复用问题。
- 1,000 帧隐藏渲染压测：`92,812 KiB` / `856 handles` / `3.44 s`，通过。
- 规模验证：常驻 0.2.2 从冷启动 161 handles → 首次打开 186 / 193 → 30 次连开 195 → 兼容委托后 192（不同构建的快照，趋势一致，无单调泄漏）。

### 6.3 Explorer.exe 增量（30 次打开）

以下为 a02（Wave 1 GPUI 基线，Arem `daily` 配置）的 `startup → burst_open` 私有内存差值，按 `1,000 KiB = 1 MB` 展示：

| 产品 | Startup KiB | 30 次打开后 KiB | 增量 KiB | 展示增量 | Handles 变化 |
| :--- | ---: | ---: | ---: | ---: | :---: |
| Windows 11 Native | 151,492 | 164,484 | 13,068 | **+13.1 MB** | 2,503 → 2,839 |
| Arem daily（Wave 1 GPUI） | 150,768 | 165,220 | 14,452 | **+14.5 MB** | 2,485 → 2,837 |
| Nilesoft 1.9.18 | 149,312 | 172,192 | 22,896 | **+22.9 MB** | 2,488 → 2,867 |

这是**整段 30 次打开**的累计增量，不是单次增量，也没有按打开次数做归一化。Arem 比原生多 1,384 KiB（+1.4 MB），比 Nilesoft 少 8,444 KiB（−8.4 MB）。

### 6.4 包体积

最终 D-02 候选包（`b93f960`）：

| 候选包 | ZIP 体积 | 字节数 | 常用路径原始体积 | Studio/兼容端原始体积 | SHA-256 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **精简（推荐，方案 A）** | **7.993 MiB** | 8,381,269 | 3.45 MiB（3,616,256 B） | 17.74 MiB（18,601,984 B） | `EFB2C5406C20AA54AFAF524F00076BB073C7CA39401520B7ECFE0A4B3E47ACDB` |
| **标准** | **8.228 MiB** | 8,627,511 | 3.45 MiB | 18.51 MiB | `E01250607C4A44FFBABE3E3A9C3B14C100C6C0BFCC20AF7C98EF76001757E53A` |
| Nilesoft Shell 1.9.18（安装目录 EXE+DLL） | 2.09 MiB | 2,190,336 | — | — | `6df6d0b9…b06f4d` / `548fb200…3fa7a6` |

体积口径提醒：

- Arem 是 **ZIP 压缩包**；Nilesoft 是**安装目录中的 EXE+DLL 原始文件**。两者不是同一种打包口径，2.09 MiB 不能直接当作“Nilesoft ZIP”来比较。
- 常用路径 `arem-runtime.exe + arem_hook.dll` 原始 **3.45 MiB**；其中 hook **540 KiB**（552,960 B），runtime 约 **2.92 MiB**（由 3.45 MiB 减去 540 KiB 得到）。Studio/兼容端 `arem-app.exe` 在精简包中为 **17.74 MiB**。
- 精简包 7.993 MiB 比原 7.00 MiB 目标高 **0.993 MiB**；这是三二进制拆分换取 1.98 MiB 零图形常驻运行时的折中，用户已确认接受。
- 包体随构建演进：Gate C 为 8.084 / 7.855 MiB，D-01 为 8.123 / 7.887 MiB，D-02 终版为 8.228 / 7.993 MiB。它们不是同一提交，不能混用 SHA 或体积。

---

## 7. Wave 1 → Wave 6 与 Gate A–D

### 7.1 可核验的里程碑

| 阶段 | 提交 / Run | 关键实测 | 结论 |
| :--- | :--- | :--- | :---: |
| **Wave 1 · A-01/A-02 基线** | `cedb8a7` / `a02-wave1-cedb8a7` | GPUI 冷态 **706.65 ms**、回收托盘 **319.63 ms**、内部冷态 **195.38 ms**；首次弹窗 96,576 KiB；210/210 样本有效 | 基线固化 |
| **Gate A · A-04 图标跳过** | `cedb8a7` / `a04-gate-a-cedb8a7-v2` | 图标 P50 `11.22 → 9.59 ms`（**−14.53%**，门槛 ≥20%）；整体像素 P95 `161.78 → 174.28 ms`（**+7.73%**，门槛 ≤5%） | **NO-GO**，默认 `icon_skip_mode = "off"` |
| **Gate B · B-04 Win32 原生渲染** | `4258b15` / `b04-gate-b-20261214-060602` | 内部冷态 `207.74 → 28.02 ms`（**−86.51%**）；回收托盘 `214.59 → 28.88 ms`（**−86.54%**）；外部冷态 `690.52 → 513.17 ms`（**−25.68%**）；回收 `362.78 → 175.38 ms`（**−51.66%**）；热复用 30/30；1,000 次零泄漏 | **GO** |
| **Wave 4 · Gate C / C-03 轻量常驻 + 便携包** | `ad6aa90` / `c03-gate-c-20261214-072603` | 冷态托盘 P50 **1.965 MiB**（2,012 KiB / 161 handles）；33 个模块，图形栈 **0**；确认式重载 OK；检查器 39 项一次取出；`--compat-server` 首弹 **643.02 ms**；标准/精简包 8.084 / 7.855 MiB | 除体积 NOTE 外 **PASS** |
| **Wave 5 · D-01 双层复测** | `8bf761c` / `d01-retest-20261214-085723` | **239/240**；冷态内部 31.93/39.08，热复用 17.42/19.27（display 4.16）；外部 536.39 / 162.47；空闲 1.98 MiB，30 次 5.027 MiB，0 GPU DLL | Layer 1 / 热态 / 零图形 PASS；Layer 2 冷态未达 150 ms；热态内存 5.027 > 5 MiB |
| **Wave 6 · 终版能力** | `b93f960` | `WarmPopupHost` 的 `PostQuitMessage` → **`WM_NULL`** 修复；P2-01–P2-06 新增 +55 项单测；后台合计 **416** 项通过 | 可进入 Gate D |
| **Gate D · D-02 全场景** | `b93f960` / `d02-compat-20261214-121005` | 实机 **20/20** 单次 **52 秒**全通过；`failed=0`；精简/标准包 7.993 / 8.228 MiB | **有条件 GO**；D-01 时默认 `native_renderer = "off"`（v0.2.4 起全新安装默认 `"enabled"`，已有配置保持原值兼容） |

### 7.2 Gate A：为什么是 NO-GO

图标跳过的目标是把图标 P50 降 ≥20%，同时不让像素 P95 回退 >5%。实测：

| 模式 | 有效/总数 | 图标 P50 / P95 | Internal P50 / P95 | 像素 P50 / P95 | 转换/候选 |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `off` | 30/30 | 11.22 / 12.50 | 13.82 / 15.34 | 159.94 / 161.78 | 17/31 |
| `observe_only` | 30/30 | 11.53 / 12.95 | 14.36 / 15.66 | 159.46 / 162.09 | 17/31 |
| `enabled` | 30/30 | **9.59 / 10.54** | **12.42 / 13.65** | 158.21 / **174.28** | 17/31（跳过 5） |

图标 P50 降幅 **14.53% < 20%**，像素 P95 回退 **7.73% > 5%**，两项门槛均未过。归档选择止损：保留实验开关，默认关闭，而不是把失败项包装成收益。

### 7.3 Gate B：Win32 原生渲染的转折

- 内部冷态从 GPUI 207.74 ms 降到 Win32 28.02 ms，回收托盘 214.59 → 28.88 ms，降幅均超过 86%，远超 ≥20% 门槛。
- 外部冷态 690.52 → 513.17 ms；回收托盘 362.78 → 175.38 ms。
- 热复用 30/30 通过；`native_renderer = trial_local_files` 的本地文件夹试用 5/5 通过；非 TXT 展示前 GPUI 回退 3/3 通过；Win32 路径零 GPUI 运行时启动。
- 托盘私有内存：Win32 冷态 3,580 KiB、回收 3,640 KiB、热复用 3,716 KiB；GPUI 对应 96,196 / 96,064 / 76,956 KiB。
- 单 EXE 阶段 `d3d11/dcomp/dwrite/dxgi` 仍因 PE 导入表被映射，但 `startup_launch_ms = null`、`gpui_displays = 0`；彻底剥离静态导入留到 Wave 4 C-02。

### 7.4 Gate C：常驻运行时与“按需兼容”

- 冷态 2,012 KiB（1.965 MiB）/ 161 handles；首次打开 2.422 MiB / 186；15 次连开 3.164 MiB / 186；兼容委托后 3.285 MiB / 192。
- 33 个已加载模块中，`d3d11/dxgi/d2d1/dwrite/dcomp/gdiplus/uiautomationcore` 图形栈计数 **0**。
- 确认式重载：有效配置 `ok=true`；损坏 TOML 返回 `ok=false`，旧配置继续由 Win32 弹窗服务。
- 一次性检查器：捕获 39 项，`TakeInspectorSnapshot` 后再次读取返回 `null`。
- 非试用场景：自动拉起 `arem-app.exe --compat-server` 展示 `Zed::Window`，首弹 **643.02 ms**；此时 `arem-runtime.exe` 仍是零图形模块、3.285 MiB。
- 体积：标准 8.084 MiB、精简 7.855 MiB；常用路径 3.352 MiB 原始 / 1.363 MiB 压缩；单 EXE 精简估算 6.722 MiB。

### 7.5 Gate D：20/20 实机兼容矩阵

Run `d02-compat-20261214-121005`，提交 `b93f960`，UTC `2026-12-14T12:10:46Z`。`total=20`、`passed=20`、`failed=0`，单次 52 秒连续执行。分类计数：场景矩阵 10、语义一致 3、布局导航 1、回退演练 6。

重点现象（均为 JSON 原始 detail）：

| 类别 | 实测 |
| :--- | :--- |
| 本地 `.txt` | `AremNativePopupWindow`，冷首次 **568.1 ms** |
| 非 `.txt`（`.log`） | 按需 `Zed::Window`，`arem-runtime` 图形 DLL **0** |
| 本地文件夹 | `AremNativePopupWindow`，**167.7 ms** |
| 同后缀多选 / 混合选区 | `Zed::Window` **183.6 ms** / **137.6 ms** |
| 不可达 UNC `\\192.0.2.1\...` | 真实管道触发，**85.5 ms** 出窗、**234 ms** 关闭，零 SMB 超时阻塞 |
| 屏幕右下角 `(3132,1722)` | 约束到 `(3132,522,3502,2088)` ⊂ 工作区，`d3d_gfx=[]` |
| Notepad++ 禁用项 | 捕获原始 HMENU：`raw_enabled=False`、`cmd_id=31110`，不强行放行 |
| 边缘/回退演练 | 绕过键 3/3、暂停接管 3/3、旧 DLL 协议 3/3、停止 runtime 3/3 均回退 `#32768`；损坏配置 2/2 保旧或降级默认 |

### 7.6 416 项后台测试的构成

| 测试面 | 数量 |
| :--- | ---: |
| `arem-core` | 121 |
| `arem-hook` | 29 |
| `arem-runtime` | 61（60 + 1） |
| `arem-win`（含 1,000 次 / 200 次泄漏与 `WM_NULL` 连续复用） | 82 |
| `arem-app`（双渲染器等价、生命周期、Wave 6B） | 116 |
| 示例测试（`menu_latency` / `native_popup` / `--smoke`） | 3 |
| GPUI 隐藏窗口冷启动 / 子菜单复用 | 2 |
| 1,000 帧隐藏渲染压测 | 1 |
| Studio 长列表滚动 | 1 |
| **合计** | **416** |

外加 `test-portable-update.ps1` 的 Legacy(4) / Single(6) / Split(7) 三代升级、回滚、篡改/错误 PE/锁文件拒收、恢复与 PowerShell 5.1 校验全项通过。

---

## 8. 诚实边界与适用范围

1. **不能宣称 Layer 2 冷态 < 150 ms。** 标准场景 Arem 536.39 ms，原生自己就要 518.32 ms；去掉第三方 COM 后原生仍需 410.36 ms，Arem 412.71 ms。150 ms 只适用于 **Layer 1 内部**（31.93 ms），不能偷换口径。
2. **默认渲染器（D-01 历史口径与 v0.2.4 现状）。** D-01 当时默认 `native_renderer = "off"`；**v0.2.4 起全新安装默认启用 Win32 原生渲染器 `native_renderer = "enabled"`**，已有配置保持原有值兼容（省略该键的旧文件仍按 `off`/GPUI 语义处理，不会静默改写）。
3. **`trial_local_files` 范围有限（历史试用档）。** 仅覆盖单个本地 `.txt`、单个本地文件夹与任务栏；透明主题、图标包、读屏、多选、其他文件类型会按需委派 `arem-app.exe --compat-server`。v0.2.4 的 `enabled` 档已覆盖任意本地文件、单个文件夹、本地驱动器、空白处与本地多选，上述回退边界仍保留。
4. **兼容委托有首次成本。** Gate C 实测首弹 **643.02 ms**；这是 `arem-app.exe` 按需启动的代价，不是常驻托盘的热路径。常驻 runtime 在委托后仍保持零图形模块。
5. **30 次热复用峰值超过 5 MiB 门槛。** `WarmPopupHost` 保留隐藏 Acrylic 窗口与 704 KiB 图标缓存后为 **5.027 MiB**；D-01 的 `tray_memory_le_5mib` 因此为 `false`。冷态 1.98 MiB 达标，热态峰值必须一起披露。
6. **包体积未达 7.00 MiB。** 精简包 7.993 MiB（+0.993 MiB）；这是用户确认接受的方案 A 折中。
7. **96.58 的换算口径。** 它对应 a02 的 96,576 KiB 十进制展示；严格二进制为 94.31 MiB。0.2.2 的 4.57 / 5.027 / 1.98 按 1,024 换算。不要把 96.58 与 94.31 当作两个样本。
8. **输入法注入是系统行为。** 微信输入法 / Windows TextInputFramework 在窗口聚焦时可能由系统侧注入 `d2d1.dll` / `dwrite.dll`；D3D / DXGI / DirectComposition / GPUI 仍为 0。不能用“绝对零 DLL”描述所有系统注入场景。
9. **单机、单版本、单组扩展。** 9 个第三方 COM、Nilesoft 1.9.18、Windows 11 26200、4K 150% DPI；结果不能外推到其他机器、其他扩展组合或其他 Nilesoft 版本。
10. **1 个 `occluded` 样本保留在分母。** 无 COM 冷态 Arem 为 14/15；没有补测、没有删分母、没有把 14/15 写成 15/15。
11. **分位数不可加。** 各阶段 P50 独立计算；`capture + queue + model + display` 与端到端 P50 有 0.6 ms 级差异，属于统计口径，不是缺失阶段。
12. **体积对照不同口径。** Arem 为 ZIP，Nilesoft 为安装目录 EXE+DLL；2.09 MiB 只用于说明安装占用，不是同格式包体排名。

---

## 9. 原始归档与脚本索引

### 9.1 `docs/baselines/wave1-cedb8a7/` 全量文件

| 文件 | 内容 |
| :--- | :--- |
| [`README.md`](baselines/wave1-cedb8a7/README.md) | 基线目录说明、A-01/A-02 关键发现与复现步骤 |
| [`environment-manifest.md`](baselines/wave1-cedb8a7/environment-manifest.md) / [`.json`](baselines/wave1-cedb8a7/environment-manifest.json) | OS、DPI、显示器、GPU、二进制 SHA-256、Explorer 模块与 HKCU 注册 |
| [`minimal-equivalent.toml`](baselines/wave1-cedb8a7/minimal-equivalent.toml) | 最小等价功能基准配置 |
| [`a02-report.md`](baselines/wave1-cedb8a7/a02-report.md) / [`.json`](baselines/wave1-cedb8a7/a02-report.json) | Wave 1 三态基线、内存四点、内部 timings |
| [`a02-samples.csv`](baselines/wave1-cedb8a7/a02-samples.csv) / [`a02-samples-template.csv`](baselines/wave1-cedb8a7/a02-samples-template.csv) | 210 条原始样本与表头模板 |
| [`a04-gate-a-report.md`](baselines/wave1-cedb8a7/a04-gate-a-report.md) / [`.json`](baselines/wave1-cedb8a7/a04-gate-a-report.json) | Gate A 图标跳过 `off` / `observe_only` / `enabled` 对照（NO-GO） |
| [`b04-gate-b-report.md`](baselines/wave1-cedb8a7/b04-gate-b-report.md) / [`.json`](baselines/wave1-cedb8a7/b04-gate-b-report.json) / [`b04-gate-b-samples.csv`](baselines/wave1-cedb8a7/b04-gate-b-samples.csv) | Gate B GPUI vs Win32、内存/模块审计、原始样本 |
| [`c03-gate-c-report.md`](baselines/wave1-cedb8a7/c03-gate-c-report.md) / [`.json`](baselines/wave1-cedb8a7/c03-gate-c-report.json) | Gate C 轻量常驻、兼容委托、包体积 |
| [`d01-retest-report.md`](baselines/wave1-cedb8a7/d01-retest-report.md) / [`.json`](baselines/wave1-cedb8a7/d01-retest-report.json) / [`d01-retest-samples.csv`](baselines/wave1-cedb8a7/d01-retest-samples.csv) | D-01 双层 150 ms 复测、239/240 样本 |
| [`d02-compat-gate-d-report.md`](baselines/wave1-cedb8a7/d02-compat-gate-d-report.md) | D-02 兼容矩阵、416 项测试、Gate D 判断 |
| [`d02-live-compat-report.json`](baselines/wave1-cedb8a7/d02-live-compat-report.json) | 实机 20/20 兼容 JSON（含 UNC 85.5 ms 等原始 detail） |

### 9.2 `scripts/` 全量脚本

| 用途 | 脚本 |
| :--- | :--- |
| 环境与基线 | [`capture-baseline-env.ps1`](../scripts/capture-baseline-env.ps1) · [`run-a02-baseline.ps1`](../scripts/run-a02-baseline.ps1) · [`measure-cold-start.ps1`](../scripts/measure-cold-start.ps1) |
| Gate A / B / C | [`run-a04-gate-a.ps1`](../scripts/run-a04-gate-a.ps1) · [`run-b04-gate-b.ps1`](../scripts/run-b04-gate-b.ps1) · [`run-c03-gate-c.ps1`](../scripts/run-c03-gate-c.ps1) |
| D-01 / D-02 | [`run-d01-retest.ps1`](../scripts/run-d01-retest.ps1) · [`run-d02-compat.ps1`](../scripts/run-d02-compat.ps1) |
| 打包与更新 | [`package-windows.ps1`](../scripts/package-windows.ps1) · [`package-lean.ps1`](../scripts/package-lean.ps1) · [`Update-Arem.ps1`](../scripts/Update-Arem.ps1) |
| 回归与升级 | [`test-background.ps1`](../scripts/test-background.ps1) · [`test-portable-update.ps1`](../scripts/test-portable-update.ps1) |

### 9.3 复现边界

归档脚本面向隔离 Explorer 与 HKCU 临时屏蔽设计；复现前应备份注册表、固定 DPI/显示器与鼠标坐标，并确认不会终止桌面 Shell。无 COM 对照必须只改 HKCU `Shell Extensions\Blocked`，不得改 HKLM。任何一次补测、删样本或换构建都会破坏与本文的 239/240 口径可比性。

### 9.4 独立测量文件、文件夹和目录空白处

这组测量使用单独的输出目录，与上面的归档基线分开统计。先退出 Arem，准备包含应用、运行时和 DLL 的同一份构建。测试会占用前台鼠标，临时切换当前用户的菜单注册与配置，结束时恢复。运行期间请勿切换窗口或编辑配置。确认日志显示恢复成功后再启动 Arem。

在仓库根目录运行。每次指定一个场景，可使用 `File`、`Folder`、`Background`、`Png`、`Zip` 和 `Exe`，同时更换输出目录。

```powershell
./scripts/run-d01-retest.ps1 -StandardOnly -AremOnly -Scene File -DistDir target/dist -OutDir target/d01-file -ColdCount 10 -WarmCount 5
```

`-AremOnly` 仅测 Arem，保留第三方扩展，不需要安装 Nilesoft。它与双版本对照参数 `-BaselineDistDir` 互斥。冷开会重新启动测试用的 Explorer 和托盘进程，热开会在一次预热后复用窗口。空白处使用空目录，无法确认点击位置时会中止。

用 Python 3.10 或更高版本运行[离线汇总脚本](../scripts/summarize-d01.py)，可同时传入多份 JSON。脚本按场景、产品、构建标签和冷暖状态合并样本。不同版本缺少构建标签时请分开汇总。旧数据缺少场景字段时按文件处理。

```powershell
python scripts/summarize-d01.py target/d01-file/d01-standard-only.json
```

首帧从抬起鼠标右键开始，直到首次观测到菜单像素变化。占比按每条有效样本的 `shell_query_to_probe_ms / pixel_change_ms` 计算后取中位数。该区间从 Arem 收到 `QueryContextMenu` 到开始探测服务，可能包括 Explorer 继续构建菜单、其他扩展执行和系统调度。仅凭这项计时无法归因到具体扩展。缺失数据用 `-` 表示，覆盖数可用于判断样本是否足够。

### 9.5 区分文件类型与 CPU 时间

`File` 为 TXT，`Png` 使用 1×1 图像，`Zip` 包含一个文本文件，`Exe` 复制待测目录中的 `arem-runtime.exe` 作为临时样例。每轮只创建当前场景的样例。在 `-StandardOnly` 下脚本通过 UI Automation 选中项目，不调用样例的打开命令。为比较三种菜单，可在已安装 Nilesoft 的测试机上省略 `-AremOnly`，此时脚本会临时切换 Arem、Windows 经典菜单和 Nilesoft 的注册状态。三组冷开按轮次轮换顺序，热开按产品分组。

每次有效观测在发出右键抬起事件前和发现首帧后各读一次 Windows 累计 CPU 时间。脚本记录两次读数的差值，单位为毫秒。读取失败不影响首帧采样，汇总会标注覆盖数。

- `owner_thread_cpu_ms` 对应隔离资源管理器顶层窗口所属的线程。该线程可能与实际执行菜单扩展的线程不同。
- `explorer_cpu_ms` 包含整个隔离资源管理器进程的所有线程。多核并行时累计值可超过首帧耗时。它不包含独立运行的 Arem 进程和其他进程的工作。

这两项都覆盖整段首帧观测，不能与 `shell_query_to_probe_ms` 相减来计算阻塞时间。系统计时粒度可能使短任务显示为零。若要判断某个扩展的影响，应进一步做相同条件的对照或分析线程跟踪。
