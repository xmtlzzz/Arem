# Arem Wave 5 · D-02 全场景兼容性回归、候选便携包与 Gate D 发布判断报告

- 基准提交：基于 `76cb75a` 追加 `WarmPopupHost` 唤醒修复（`PostQuitMessage` → `WM_NULL`，消除长驻线程 `QS_QUIT` 粘连导致连续复用偶发 `0 ms` 秒退；分支 `feat/wave1-roadmap`，隔离 worktree `Arem-wave1`，主工作区 `Arem` `main@cedb8a7` 零改动）
- 交付架构（用户确认方案 A）：三二进制拆分（`arem-runtime.exe` + `arem-app.exe` + `arem_hook.dll`），默认配置保持 `native_renderer = "off"`（单 EXE 兼容默认路径），开启 `native_renderer = "trial_local_files"` 时启用零图形栈轻量常驻运行时（本地 `.txt` / 本地文件夹 / 任务栏走 Win32 原生绘制，其余场景/图标包/透明主题/读屏按需委派 `arem-app.exe --compat-server`）。
- 严格分表原则：按路线图第 08/10 节要求，**后台自动化检查**与**实机桌面验证**分开记录，绝不混用内部耗时替代用户体感耗时，绝不剔除慢样本或隐藏限制项。

---

## 1. 表 A · 后台自动化检查（Commit `76cb75a`，`scripts/test-background.ps1 -Offline`）

全程在 `D:\cargo-target\Arem-wave1` 离线执行，零前台桌面点击、零注册表修改、零失败：

| 检查项 | 覆盖范围 | 实测结果 | 判定 |
| :--- | :--- | :--- | :---: |
| `cargo fmt --all --check` | 全工作区 Rust 格式化 | 0 差异 | PASS |
| `cargo clippy --locked --offline --workspace --all-targets --no-deps -- -D warnings` | 全工作区严格零警告 | 0 警告 / 0 错误 | PASS |
| `arem-core` 单元测试 | 配置/规则/选区/图标替换清单/共享 `MenuView` 契约 | **103 passed, 0 failed** | PASS |
| `arem-hook` 单元测试 | Hook 图标统计/延迟分支/协议兼容 | **29 passed, 0 failed** | PASS |
| `arem-runtime` 单元与管道所有权测试 | 单实例管道所有权/确认重载/一次性检查器/策略/任务栏/UNC 拒绝 | **50 + 1 = 51 passed, 0 failed** | PASS |
| `arem-win` 单元测试（含泄漏与边缘防回归） | 1,000 次全建毁零泄漏 + 200 次 `WarmPopupHost` 零泄漏 + `WM_NULL` 连续复用不粘连 `QS_QUIT` + `WM_MOUSELEAVE` 保活 + `80 ms` 打开期失焦防抖 + 704 KiB 图标缓存上限 | **75 passed, 0 failed** | PASS |
| `arem-app` 单元测试与双渲染器等价校验 | 5 场景 × 2 语言 `ResolvedMenu`/`MenuView` 等价 + 生命周期 | **96 passed, 0 failed** | PASS |
| `menu_latency` / `native_popup` 示例测试 | 像素阈值 + 3 主题 × 4 DPI（96/120/144/192）离屏渲染与延迟分支代次拒绝 | **1 + 2 = 3 passed** | PASS |
| `popup::hidden_tests::cold_hidden_root` | GPUI 隐藏窗口冷启动（`total=280.4 ms`, `86,140 KiB`） | **1 passed** | PASS |
| `popup::hidden_tests::hidden_root_defers_and_reuses_child` | GPUI 隐藏根与子菜单按需创建/复用/无头回收 | **1 passed** | PASS |
| `popup_stress::stress_hidden_menu_frames` | 1,000 帧隐藏渲染压测（`84,972 KiB` / `723 handles` / `3.13 s`） | **1 passed** | PASS |
| `studio::scroll_tests::studio_nested_rule_scrolling` | Studio 长列表滚动可达最后一项 | **1 passed** | PASS |
| `scripts/test-portable-update.ps1` | Legacy(4) / Single(6) / Split(7) 三代升级、回滚、篡改/错误 PE/锁文件拒收、恢复与 PowerShell 5.1 校验 | **全项通过** | PASS |

---

## 2. 表 B · 实机桌面验证汇总（D-01 性能复测 + D-02 20 项兼容性与回退演练）

### 2.1 D-01 双层 150 ms 性能复测（Commit `8bf761c`，239/240 有效样本，详见 `d01-retest-report.md`）

| 指标类别 | 路线图验收线 | `arem-runtime` Win32 实测 | 同机对照（Windows 原生 / Nilesoft `1.9.18`） | 判定 |
| :--- | :--- | :--- | :--- | :---: |
| **层 1 · 冷态（新 Explorer + 新托盘）探测→可见** | P50 < 150 ms，P95 ≤ 220 ms | **31.93 ms / 39.08 ms**（15/15） | — | **PASS** |
| **层 1 · 冷态（热 Explorer + 回收托盘）探测→可见** | P50 < 150 ms，P95 ≤ 220 ms | **32.28 ms / 37.32 ms**（15/15） | — | **PASS** |
| **层 1 · 标准场景热复用（内部）** | P50 ≤ 20 ms，P95 ≤ 35 ms | **17.42 ms / 19.27 ms**（30/30，display **4.16 ms**） | — | **PASS** |
| **层 1 · 无第三方 COM 对照热复用（内部）** | 观察对照 | **12.25 ms / 13.76 ms**（15/15，display **3.96 ms**） | — | **PASS** |
| **层 2 · 标准场景冷态松键→像素变化** | P50 < 150 ms 方可对外宣称 | **536.39 ms / 581.72 ms**（15/15） | 原生 **518.32 ms**（`+18.1 ms`） / Nilesoft **725.64 ms**（快 **`189.3 ms`**） | **未达外宣线（如实披露）** |
| **层 2 · 标准场景热复用松键→像素变化** | 同机对照 | **162.47 ms / 178.03 ms**（30/30） | 原生 **163.29 ms**（快 `0.82 ms`） / Nilesoft **210.67 ms**（快 **`48.2 ms`**） | **优于原生与 Nilesoft** |
| **层 2 · 无第三方 COM 对照冷态 / 热复用** | 隔离第三方 COM 扩展观察系统等待 | 冷 **412.71 ms** / 热 **129.88 ms** | 原生 冷 **410.36 ms** / 热 **128.86 ms**；Nilesoft 冷 **593.19 ms** / 热 **176.03 ms** | **紧贴系统底噪** |
| **冷态常驻托盘内存 & 零图形栈** | 冷态 P50 ≤ 5 MiB，0 图形 DLL | 冷态 P50 **1.98 MiB**，0 图形 DLL（30 次连开含常驻复用 Acrylic 窗口后 **5.027 MiB**） | 对比 GPUI ~96 MiB 下降 **94.8%–97.9%** | **冷态 PASS（热态峰如实披露）** |

> [!NOTE]
> `76cb75a` 仅在 `window.rs` 中增加 `80 ms` 打开期失焦防抖（一次 `Instant::now()` 记录与时间戳比较），不增加热路径分配或图形依赖。

### 2.2 D-02 全场景兼容性清单与 6 项回退演练（`scripts/run-d02-compat.ps1` 解锁桌面实测结果）

> [!IMPORTANT]
> 以下 **20/20 全项**已在未锁屏桌面基于修复 `PostQuitMessage` → `WM_NULL` 后的最新候选解压包**单次连续通过**（见 [d02-live-compat-report.json](file:///c:/Users/Administrator/Desktop/code/Arem-wave1/docs/baselines/wave1-cedb8a7/d02-live-compat-report.json)，`all_passed = true`、`passed = 20/20`、`failed = 0`）。本轮实机测试直接捕获并根治了 `WarmPopupHost` 长驻线程调用 `PostQuitMessage(0)` 导致 `QS_QUIT` 粘连、后续复用弹窗在 `GetMessageW` 瞬间 `0 ms` 退出的真实桌面缺陷。

| 分类 | 检查项 | 实测现象与实际回退次数 | 结果 |
| :--- | :--- | :--- | :---: |
| **场景矩阵** | 本地 `.txt` 单文件（Win32 原生） | `AremNativePopupWindow`（`539.1 ms` 冷首次） | PASS (1/1) |
| **场景矩阵** | 非 `.txt` 文件 `.log`（按需 GPUI 兼容） | `Zed::Window`（`Arem Menu`），`arem-runtime` 图形 DLL `0` | PASS (1/1) |
| **场景矩阵** | 本地文件夹（Win32 原生） | `AremNativePopupWindow`（`138.3 ms`） | PASS (1/1) |
| **场景矩阵** | 文件夹空白处（`Directory\Background`） | `Zed::Window`（`Arem Menu`） | PASS (1/1) |
| **场景矩阵** | 同后缀多选（`alpha.txt + beta.txt`） | `Zed::Window`（`169.9 ms`） | PASS (1/1) |
| **场景矩阵** | 混合选区（`alpha.txt + sample-dir`） | `Zed::Window`（`107.5 ms`） | PASS (1/1) |
| **场景矩阵** | 桌面目录空白处 | `AremNativePopupWindow`（`Arem Menu`） | PASS (1/1) |
| **场景矩阵** | 虚拟目录（此电脑 `::{20D04FE0-...}`） | 稳定弹出（`#32768`，零崩溃/零阻塞） | PASS (1/1) |
| **场景矩阵** | 任务栏模式热挂载（`taskbar_menu="right_click"`） | `reload_ok=True`，进程存活，Direct3D 图形 DLL `0` | PASS (1/1) |
| **场景矩阵** | 不可达 UNC 网络路径（`\\192.0.2.1\...`） | 经真实管道触发，**`85.9 ms`** 出窗、`236 ms` 关闭（**零 SMB 超时阻塞**） | PASS (1/1) |
| **语义一致** | 行内重命名（取消 + 确认） | Win32 快捷栏点击重命名，`fgMatch=True`；取消保留 `rename-probe.txt`，确认真实改名为 `rename-confirmed.txt` | PASS (2/2) |
| **语义一致** | Notepad++ 启用态一致 | 实时检查器捕获原始 HMENU：`AremNativePopupWindow`（`153 ms`），`以 Notepad++ 编辑`（`cmd_id=31110`, `raw_enabled=False`），不强行放行禁用项 | PASS (1/1) |
| **语义一致** | 日常配置双终端命令保留 | `--check-config` 通过（10 顶层项、6 原生规则），检测到 3 条终端命令动作完整保留 | PASS (3) |
| **布局导航** | 屏幕右下角边缘约束 + 键盘导航 | 右键 `(3132,1722)` 弹窗约束在 `(3132,624,3502,2088)` ⊂ 工作区 `(0,0,3840,2088)`，`Down/Down/Up/Esc` 正常收起，`d3d_gfx=[]` | PASS (1/1) |
| **回退演练** | 原生绕过键（`escape_key="alt"` + `Alt`+右键） | 实际回退 Windows 原生 `#32768`：**3/3** | PASS (3/3) |
| **回退演练** | 暂停接管（`enabled=false`） | 实际回退 Windows 原生 `#32768`：**3/3** | PASS (3/3) |
| **回退演练** | 应用隐藏与恢复（隐藏 Notepad++） | `hide_ok=True`、`restore_ok=True`、`h=True/AremNativePopupWindow`、`r=True/AremNativePopupWindow`，Windows HKLM 注册表 100% 未改动 | PASS (1/1) |
| **回退演练** | 损坏配置（热重载拒收 + 冷启动降级默认） | 热重载返回 `ok=false` 并保留原配置继续由 `AremNativePopupWindow` 服务（1/1）；损坏 TOML 冷启动仍以默认配置响应 `pong`（1/1） | PASS (2/2) |
| **回退演练** | 旧 DLL 协议降级（`0.1.0` 无 `icon_skip_capable`） | 实际兼容响应 `pong`（`icon_skip=null`）：**3/3** | PASS (3/3) |
| **回退演练** | 新版应用退出回退（停止 `arem-runtime.exe`） | Explorer 立即回退 Windows 原生 `#32768` 零卡死：**3/3** | PASS (3/3) |

---

## 3. 候选便携包清单（独立目录，互不覆盖，含 `WM_NULL` 修复）

两个候选包均在 `D:` 独立输出目录构建，已通过 PE 零图形导入校验、双端 `--check-config` 校验、SHA-256 校验及 `Update-Arem.ps1 -VerifyOnly`（`exit=0`）：

| 候选包 | 路径 | ZIP 体积 | 常用路径（runtime + hook） | Studio/兼容（app） | SHA-256 | `-VerifyOnly` |
| :--- | :--- | ---: | ---: | ---: | :--- | :---: |
| **标准候选包** | `D:\cargo-target\Arem-wave1\candidate-dist\Arem-0.2.2-windows-x64.zip` | **8.127 MiB** (`8,521,472 B`) | `3.40 MiB` 原始 | `18.16 MiB` 原始 | `00B0FDE3BC5C6FEB96363D146F8D90B4E8B4B99EAEEFDA23CE1969BEF2B84E92` | **PASS** |
| **精简候选包（推荐，方案 A）** | `D:\cargo-target\Arem-wave1\candidate-lean\Arem-0.2.2-windows-x64.zip` | **7.892 MiB** (`8,275,186 B`) | `3.40 MiB` 原始 (`3,567,616 B`) | `17.40 MiB` 原始 (`18,243,584 B`) | `C40E994ADB56EA2F0682E9F61AC384A5383D2E4A46B30E0C0E919CD75A08FBBD` | **PASS** |

---

## 4. Gate D 发布判断、适用范围与公开限制说明

### 判定结论：**有条件通过（GO — 可作为三二进制实验候选版发布，保持默认 `native_renderer = "off"`）**

1. **已达成项**：
   - **层 1 内部响应全部达标**：冷态 `31.93 / 39.08 ms`（远优于 `< 150 / ≤ 220 ms`）、回收托盘 `32.28 / 37.32 ms`、热复用 `17.42 / 19.27 ms`（优于 `≤ 20 / ≤ 35 ms`，`display` 仅 `4.16 ms`）。
   - **同机用户体感全面领先 Nilesoft `1.9.18` 并紧贴 Windows 原生**：冷态 `536.39 ms` vs 原生 `518.32 ms` / Nilesoft `725.64 ms`；热态 `162.47 ms` vs 原生 `163.29 ms` / Nilesoft `210.67 ms`。
   - **极低常驻占用**：冷态 `arem-runtime.exe` 私有内存 P50 **`1.98 MiB`**（PE 导入与空载/常规右键均 0 图形 DLL），较 GPUI 常驻（~96 MiB）降低约 **97.9%**。
   - **稳定性与可逆升级零回归**：全套后台检查 358 项测试 + 4 项 GPUI 隐藏/千帧/滚动测试 + 三代便携包升级回滚测试全部 100% 通过；实机 20/20 场景/语义/边缘/回退演练单次连续全项通过，且实测过程中提前捕获并修复了 `WM_MOUSELEAVE` 停表、`80 ms` 打开期失焦闪退及 `WarmPopupHost` `PostQuitMessage` → `QS_QUIT` 粘连三处真实桌面 Bug。
2. **必须公开说明的未达标项与适用范围**：
   - **层 2 冷态用户体感未低于 150 ms（不得对外宣称“首次右键 < 150 ms”）**：本机标准场景下裸 Windows 原生菜单冷态自身已需 `518.32 ms`（屏蔽第三方 COM 扩展后仍需 `410.36 ms`），Arem 仅引入约 `+18 ms`（无第三方扩展 `+2.35 ms`），对外仅可分别披露层 1 内部 `31.93 ms` 与层 2 实测 `536.39 ms`（对比原生 `518.32 ms` / Nilesoft `725.64 ms`）。
   - **全包体积为方案 A 折中（`7.887 MiB` > 原 `7.00 MiB` 目标）**：用户已明确接受三二进制拆分带来的 ~`0.89 MiB` 压缩体积增量以换取 `1.98 MiB` 零图形常驻运行时（常用路径压缩仅 `1.381 MiB`）。
   - **连续 30 次热复用后的活跃内存峰值**：启用 `WarmPopupHost` 保留隐藏 Acrylic 窗口与 704 KiB 图标缓存后，连续 30 次连开后进程私有内存为 `5.027 MiB`（冷态待机为 `1.98 MiB`），且系统输入法（如微信输入法 / Windows TextInputFramework）在窗口点击聚焦时可能由系统侧注入 `d2d1.dll`/`dwrite.dll`（Direct3D/DXGI/DirectComposition 与 GPUI 全程为 0）。
   - **默认渲染器保持 `off`**：当前 Win32 原生渲染器试用范围仍为单个本地 `.txt`、单个本地文件夹及任务栏，透明主题/图标包/读屏/多选/其他文件通过 `--compat-server` 无缝兜底；解锁桌面单次 20/20 最终签收已完成，可平稳进入 Wave 6（`P2-01`–`P2-06`）。
