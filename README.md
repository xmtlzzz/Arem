<p align="center">
  <img src="assets/arem-icon-256.png" width="96" height="96" alt="Arem">
</p>

<h1 align="center">Arem</h1>

<p align="center"><strong>用 Rust 与 GPUI 打造的 Windows 11 轻量自定义右键菜单与可视化编辑器</strong></p>

<p align="center"><a href="https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9"><img src="https://img.shields.io/badge/release-v0.2.9-2ea44f?style=flat-square" height="20" alt="Release v0.2.9"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?style=flat-square&logo=windows11&logoColor=white" height="20" alt="Windows 11 x64"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/Rust-1.100.1%20%2B%20GPUI-CE422B?style=flat-square&logo=rust&logoColor=white" height="20" alt="Rust + GPUI"></a> <a href="https://github.com/xmtlzzz/Arem/actions/workflows/windows.yml"><img src="https://img.shields.io/github/actions/workflow/status/xmtlzzz/Arem/windows.yml?branch=main&style=flat-square&label=CI" height="20" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" height="20" alt="MIT License"></a></p>

<p align="center">简体中文 · <a href="README.en.md">English</a> · <a href="https://xmtlzzz.github.io/Arem/">官网展示页</a></p>

![Arem Studio 可视化编辑器与实时预览](docs/images/arem-studio-zh.png)

<p align="center"><sub>Arem Studio：左边改规则，右边实时预览。菜单检查器可以捕获真实的 Windows 右键菜单，并解释每条规则的命中、覆盖与未命中原因。</sub></p>

Arem 把 Windows 11 右键菜单变成可编排的工作台：把「在终端中打开」置顶，把低频系统命令收进子菜单，或只在选中某类文件时显示自己的工具。你不需要手写 `.nss` 配置，在 Studio 里所见即所得地改完、预览、保存即可。

**v0.2.9** Studio 外观选中「自定义」后直接展开可视化自定义主题面板，支持配色基底、6 项取色器弹窗（色板与 HSLA/透明度滑块）及自定义快照记忆；自定义菜单的「适用目标 → 自定义」就地展开多选目标标签。优化 Win32 菜单中文首帧字形预热、跨多屏 DPI 切换重排与多级浮层 Esc 行为，并加固安装包替换映射 DLL 时的回滚及静默更新路径校验。

## 为什么选择 Arem？

| 核心优势 | 说明 |
| --- | --- |
| **可视化 GPUI Studio + 实时预览** | 免手写 `.nss` 配置文件。所见即所得编排、实时预览主题与布局；菜单检查器捕获真实右键菜单，并解释每条规则**命中 / 被覆盖 / 未命中**的原因。 |
| **可选轻量常驻** | Win32 模式的 `arem-runtime.exe` 不链接 Direct3D 或 GPUI，并已内嵌托盘图标（`assets/arem-app.ico`）。v0.2.9 后台空闲常驻完整菜单 **2.13 MiB / 180 句柄**，自定义优先 **2.22 MiB / 185 句柄**，全部 **0 个图形 DLL**。历史样本中，v0.2.1 的 GPUI 进程首次弹出后占用 94.31 MiB 私有内存，首次弹出与空闲处于不同阶段，不能直接计算节省比例。 |
| **按需加载子菜单** | v0.2.9 完整系统菜单热启动 P50 **173.85 ms**（同机 Windows 经典 175.09 ms、Nilesoft 223.73 ms），冷启动 **547.56 ms**（Windows 经典 552.26 ms、Nilesoft 753.28 ms），仍由 Explorer 与第三方 Shell 扩展主导。按需开启自定义优先后首屏冷/热 P50 为 **20.05 / 19.77 ms**，完整系统菜单仍按需展开。 |
| **非侵入、可秒级回退的安全设计** | 仅写当前用户 `HKCU`，绝不改动 `HKLM` 或禁用第三方插件；Hook 安装与卸载串行化，命名管道仅允许当前用户访问（当前用户 DACL）；按住绕过键、暂停接管、Arem 未启动或进程退出均即时回退 Windows 原生菜单。配置损坏时热重载会拒收，冷启动降级为默认配置。 |
| **完整可扩展规则引擎** | 条件表达式与只读文件探测（UNC 零 SMB 阻塞、UNC 图标提取防护）、右键应用管理、本地图标包、分文件 TOML 模块（冲突预览 + 一键撤销）、虚拟目录与任务栏空白处菜单；`shell_command` 支持 `AREM_SEL_*` 与 PowerShell / cmd 安全引用模板。 |

## 能做什么？

| 需求 | Arem 的做法 |
| --- | --- |
| **整理原有菜单** | 按标题、命令动词和父菜单路径匹配系统与第三方命令，支持隐藏、改名、换图标、置顶、置底和分组；动态标题可用 `find` 通配。 |
| **添加自己的工具** | 按文件类型、扩展名和选择数量显示命令；支持启动程序、复制文本、打开网址和执行脚本。 |
| **快速找到命令** | 顶部快捷栏提供剪切、复制、粘贴、重命名、删除和属性；直接键入文字即可搜索子菜单。 |
| **看全长菜单** | 按工作区与缩放比例自动分栏，优先完整展开；仍超高时隐藏滚动条，支持滚轮、上下边缘悬停和键盘翻页。 |
| **调整外观** | 在 Studio 中预览主题、Acrylic 透明度、字体、密度和间距；界面支持简体中文与英文。 |
| **加速文件右键** | 在 **Studio → 系统集成 → 文件菜单加速** 图形化配置 `custom_first_extensions`（`:documents` / `:images` / `:archives` / `:folders` / `:multi` / `:slow` 一键勾选，自定义扩展名支持逗号/分号/空格/换行分隔并保留 `:token`）、`fast_menu_extensions` 与 `light_icon_extensions`，也可用 Studio 搜索直接跳转；`:folders` 只匹配单个本地固定磁盘常规文件夹，`:multi` 只匹配经核实的 2–64 个同父目录本地项，首屏提供本地化的「完整菜单 / Full menu」入口。 |
| **安全执行脚本命令** | `shell_command` 注入 `AREM_SEL_*` 环境变量（多选另含换行分隔的 `AREM_SEL_PATHS`），并提供 `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` 与 `@sel.path_cmd` / `@sel.dir_cmd` 安全引用模板；`launch` 不注入这些环境变量。 |
| **多标签与系统字体** | 多标签 Explorer 使用 STA 活动视图匹配（容忍 ±4 px 指针抖动），COM 懒初始化并在空闲 5 秒后释放、离开 Explorer 250 ms 退避；系统字体变化通过 `WM_SETTINGCHANGE` 实时刷新，UNC 图标提取带防护。 |

## 真实工作流

- **把「打开方式」收干净**　只隐藏该子菜单里的 Visual Studio Code，不影响其他位置的同名命令；`parent_path = ["verb:openwith"]` 精确限定作用域。
- **按文件类型给工具**　右键 `report.pdf` 直接复制 `report`；或只在首项是小于 1 KiB 的 TXT 时显示命令，条件写在 `where_expr` 里。
- **调试“为什么这条规则没生效”**　用菜单检查器采集一次真实右键，逐条查看命中顺序、被哪条 Hide 覆盖、以及未命中的具体条件；拖到同级目标项前即可调整顺序。
- **给任务栏加自己的入口**　在 **系统集成 → 任务栏空白处** 开启 `Ctrl + 右键`，再用 `targets = ["taskbar"]` 添加显示设置、终端或任意命令；不需要重启 Explorer。

## 实机性能对比（v0.2.9 · 2026-12-24）

在本机 Windows 11 经典菜单模式下，保留第三方扩展，右键单个本地 TXT 文件。以下为完整菜单从松开右键到首个像素变化的 P50 / P95，单位为毫秒。每格 10 次，P95 取最大值（[120 条 v0.2.9 原始数据](docs/baselines/v0.2.9-menu.csv)）。

| 完整菜单 | 冷启动 | 热启动 |
|---|---:|---:|
| Arem 0.2.9 | 547.56 / 626.93 | 173.85 / 191.49 |
| Windows 11 | 552.26 / 578.13 | 175.09 / 192.27 |
| Nilesoft 1.9.18 | 753.28 / 902.07 | 223.73 / 226.34 |

Arem 内部从探测到显示的冷/热中位数为 23.11 / 16.23 ms（冷开显示 12.11 ms），后台空闲常驻 2.13 MiB / 180 句柄 / 0 个图形 DLL。见[详细结果与历史对比](docs/performance.md)。

显式为 TXT 开启「自定义优先」并在右键前悬停 220 ms 后，轻量首屏冷开 / 热开中位数为 **20.05 / 19.77 ms**（命中 19/20；冷开第 1 轮放行至完整菜单 554.95 ms，已保留计入 P95）。此时仅展示自定义命令与完整菜单入口，后续展开完整菜单时间另计。

### 在 Studio 中直接配置文件菜单加速

无需手改 `config.toml`：打开 **Studio → 系统集成 → 文件菜单加速**，即可一键勾选内置分组 `:documents`（文档）、`:images`（图片）、`:archives`（压缩包）、`:folders`（普通本地文件夹）、`:multi`（多选）与 `:slow`（本会话慢菜单自动学习），并在输入框中填写自定义扩展名（支持逗号、分号、空格或换行分隔；保留 `:token`、大小写不敏感去重）；下方高级区域默认折叠、可手动展开，从 Studio 搜索跳转到该设置区时会自动展开，可配置 `fast_menu_extensions` 与 `light_icon_extensions`，界面会提示它们需要 Win32 原生渲染器且启用系统原生菜单项（`show_native_items = true`），同一扩展名同时出现时以 `custom_first_extensions` 为准。`:folders` 只匹配单个本地固定磁盘常规文件夹，跳过重解析点、UNC、快捷方式、多选、空白处等；`:multi` 默认关闭，仅匹配经核实的 2–64 个同父目录本地固定磁盘常规文件/文件夹，跳过 UNC、快捷方式、重解析点与混入非法项的选区；首屏提供本地化的「完整菜单 / Full menu」入口，文件组不会让文件夹进入自定义首屏。Studio 搜索支持「文件菜单加速」「自定义优先」「快速菜单」「轻量图标」「多选」「custom_first」「fast_menu」「light_icon」「:folders」「:multi」「:slow」等中英文关键词直达该设置区。详见[文件菜单模式](docs/file-menu-modes.md)。

> 早期 2026-12-18 的[提前窗口预热](docs/early-popup-prewarm.md)小型实验与[按文件类型调整首次右键](docs/file-menu-modes.md)说明仍保留在文档中；v0.2.4（2026-12-19，`9e0a8a6`）与 Arem 0.2.2 D-01（commit `8bf761c`，239/240 有效样本）历史基线完整保留在[性能报告](docs/performance.md)中，其中 D-01 的 Explorer 内存增量来自 A-02 基线（`cedb8a7`），30 次累计增量为 Arem `+14,452 KiB`、原生 `+13,068 KiB`、Nilesoft `+22,896 KiB`。`v0.2.5`、`v0.2.6` 与 `v0.2.7` 发布包未签 Windows Authenticode 证书，仍使用 `.sha256` 与 ECDSA P-256 更新签名 `.sha256.sig`。

## 界面与架构一览

<p align="center">
  <img src="docs/images/arem-popup-preview.png" width="760" alt="Arem Acrylic 弹出菜单与浮动展开子菜单">
</p>

<p align="center"><sub>Acrylic 弹出菜单 + 浮动展开子菜单：快捷栏、分组、图标和键盘导航都保持原生手感。</sub></p>

<p align="center">
  <img src="docs/images/architecture-split.svg" width="880" alt="Arem 三二进制架构">
</p>

- **`arem-runtime.exe`**：零图形栈常驻托盘（内嵌 `assets/arem-app.ico` 图标）、IPC（仅当前用户可访问的命名管道 DACL）、配置与规则、任务栏菜单、Win32 原生菜单桥；通过 `arem-win::taskbar` 实现多标签 Explorer 的 STA 活动视图匹配（±4 px 指针抖动容忍）、COM 懒初始化与空闲 5 秒释放；支持 `--stop-resident` 优雅退出并等待管道释放。
- **`arem-app.exe`**：GPUI Studio（含图形化文件菜单加速与搜索跳转）、实时预览、菜单检查器，以及按需拉起的 `--compat-server` 兼容渲染；它响应 `StopResident` / `ReloadConfig`、随常驻进程退出、空闲零轮询，不重复挂载任务栏 Hook。
- **`arem_hook.dll`**：Explorer 内的 Rust Shell 扩展，负责 `HMENU` 与懒加载子菜单捕获；Hook 安装/卸载串行化。

## 安全、可逆、可审计

- **只写当前用户**　注册、经典菜单开关、虚拟文件夹关联都在 `HKCU`；不改 `HKLM`，不卸载或禁用其他右键扩展；命名管道使用当前用户 DACL，Hook 安装串行化避免并发竞争。
- **随时绕过**　按住 `Win` 或 `Ctrl + Shift` 再右键；也可在 `escape_key` 改为 `shift` / `alt` / `none`。
- **失败即放行**　Arem 未启动、被禁用、DLL 不可用或连续三次弹窗失败时，右键回到 Windows 原生菜单；30 秒后自动重试。
- **脚本安全传参**　`shell_command` 注入 `AREM_SEL_*` 环境变量，并提供 `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` 与 `@sel.path_cmd` / `@sel.dir_cmd` 安全引用模板，降低不可信文件名注入风险；`launch` 不注入 `AREM_SEL_*`。
- **干净卸载**　安装包在删除文件前自动执行 `--stop-resident` 与 `--unregister-hook`，并询问是否删除个人配置；便携版可运行 `Update-Arem.ps1 -InstallDir <目录> -Uninstall`。Arem 只还原由它启用且有有效备份的经典菜单设置。

## 设计边界

- Arem 使用**自己的 TOML 格式**，规则设计受 Nilesoft Shell 启发，**不能把 `.nss` 当作可直接运行的配置**；系统集成会提示重叠注册，但不会改动对方。v0.2.6 通过 `arem-app.exe --convert-nss <file.nss>` 离线 CLI 与 **系统集成 → 导入 → 从 .nss 转换** 提供尽力而为的 `.nss` → Arem TOML 迁移助手，列出结构化警告并支持一键撤销；结果需人工核对，不是完整兼容层。
- Win32 原生渲染器自 v0.2.4 起在全新配置中默认启用（v0.2.5 / v0.2.6 / v0.2.8 / v0.2.9 延续，旧配置保持原设置），可在 Studio 切换「GPUI」「Win32 试用」或「Win32 原生」。原生档覆盖任意本地文件、单个文件夹、本地驱动器、文件夹/桌面空白处、本地多选、虚拟目录、UNC 网络路径、本地图标包（SVG/PNG/ICO，含明暗变体与资源预算）以及保留 Alpha 的 Acrylic / Mica / 透明主题与不透明度低于 1.0 背景，并实时响应 `WM_SETTINGCHANGE` 刷新系统字体；`enabled` 档仅活动屏幕阅读器（以及 `trial_local_files` 的非本地场景）仍自动交给 `--compat-server`。
- 更新脚本不会定期联网，只在你手动运行时访问正式 Releases。
- **Studio 内手动更新**　在 **系统集成 → 软件更新** 点击「检查更新」时才会访问 GitHub Releases；下载后本地校验 SHA-256、ECDSA P-256 更新签名与 PE 头。已安装版静默原地同步升级并自动重开 Studio，便携版则打开标准安装向导。没有后台轮询。

## 快速开始

> v0.2.9 的安装器、EXE 和 DLL 未签 Windows Authenticode 证书；每个发布包均附带 `.sha256` 与 ECDSA P-256 更新签名（`.sha256.sig`）。运行前请[核对安装包或 ZIP 的 SHA-256 与签名](https://xmtlzzz.github.io/Arem/?lang=zh#verify)。

v0.2.4 起，Studio 与便携更新脚本在联网升级时会使用内置公钥自动验证带版本的包名和摘要签名，缺少或无效签名会中止安装。该更新签名与 Windows Authenticode 相互独立，详见[发布签名流程](docs/release-signing.md)。

1. 从 [Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9) 下载 **`Arem-0.2.9-windows-x64-setup.exe`（推荐）** 并运行。向导默认注册右键菜单 Hook、启用经典菜单并设置登录启动；安装目录位于 `%LOCALAPPDATA%\Programs\Arem`，纯当前用户、不弹 UAC。
   便携用户可下载 `Arem-0.2.9-windows-x64.zip`，解压到固定目录并保持 `arem-app.exe`、`arem-runtime.exe`、`arem_hook.dll` 同目录。
2. 启动 Arem Studio，在 Studio 里预览布局、主题和命令，满意后保存。
3. 打开 **系统集成** 确认 Hook 与经典菜单状态；安装包已自动完成注册。便携版请依次点击 **启用经典菜单** → **注册 Hook** → **启用 Arem**，完成文件操作后再 **重启资源管理器**。

从源码构建（Rust 1.100.1，见 [`rust-toolchain.toml`](rust-toolchain.toml)）：

```powershell
git clone https://github.com/xmtlzzz/Arem.git; cd Arem
cargo build --locked --workspace
.\target\debug\arem-app.exe --preview-popup
```

详细的安装、临时绕过、卸载与任务栏说明见 [快速开始](docs/getting-started.md)，升级/回退与登录启动见 [便携版指南](docs/PORTABLE.md)。

### 安装目录里的三个文件

| 文件 | 作用 |
| --- | --- |
| `arem-runtime.exe` | 常驻托盘（内嵌图标）、IPC（当前用户命名管道 DACL）、规则与任务栏菜单；零 GPUI / Direct3D。 |
| `arem-app.exe` | Studio（含图形化文件菜单加速）、实时预览、菜单检查器，以及按需 `--compat-server` 兼容渲染。 |
| `arem_hook.dll` | Explorer 内的 Shell 扩展，读取原生菜单与懒加载子菜单；安装/卸载串行化。 |

### 升级前

- 安装包会先调用 `arem-runtime.exe --stop-resident` 优雅停止旧常驻进程及其 `--compat-server`（等待命名管道释放），再覆盖程序文件；配置和图标包不会被覆盖。
- 便携版请保存 Studio 草稿并备份整个 `%APPDATA%\Arem`（含 `imports` 与 `icons`），再用 `Update-Arem.ps1` 或完整解压新包，**三个二进制必须一起替换**，不要新旧混搭。
- 卸载安装包时会自动注销 Hook，并在非静默模式下询问是否删除 `%APPDATA%\Arem`，默认保留。

### 菜单渲染器与维护命令

在 **系统集成 → 菜单渲染器** 可在 `GPUI`、`Win32 试用`、`Win32 原生`（自 v0.2.4 起新配置默认）之间切换并保存。对应配置项为 `[behavior] native_renderer = "off" | "trial_local_files" | "enabled"`。

安装包与卸载器通过 `arem-runtime.exe` 的零图形栈命令完成维护，也可以手动执行：

| 命令 | 用途 |
| --- | --- |
| `--stop-resident` | 向正在监听的常驻实例发送优雅退出请求，同时停止按需拉起的 `--compat-server` 并等待命名管道释放；未运行时幂等返回 0。 |
| `arem-app.exe --compat-server` | 兼容渲染进程，由常驻运行时按需拉起；响应 `StopResident` / `ReloadConfig`，随常驻进程退出，空闲零轮询，不重复挂载任务栏 Hook。 |
| `--register-hook` | 注册同目录 `arem_hook.dll`（仅 HKCU）。 |
| `--unregister-hook` | 注销 Hook，并按备份还原 Arem 拥有的经典菜单设置。 |
| `--cleanup` | 一键注销 Hook、移除 Arem 登录启动项、停止常驻进程、重启资源管理器，并检查旧 `arem_hook.dll` 是否仍被占用。 |
| `--enable-classic-menu` / `--disable-classic-menu` | 切换 Windows 11 经典右键菜单。 |
| `--restart-explorer` | 显式重启资源管理器以加载 DLL。 |

### 常用快捷键

- `↑` / `↓` 选择，`Home` / `End` 跳首尾，`Page Up` / `Page Down` 翻页。
- 多栏时 `←` / `→` 跨栏，`→` 优先展开子菜单；`Esc` 逐级退出或关闭。
- 直接键入文字搜索子菜单；`Ctrl + Shift` 或 `Win` + 右键临时绕过 Arem。

## 文档导航

| 分类 | 指南 |
| --- | --- |
| **上手** | [快速开始](docs/getting-started.md) · [便携版安装、升级与回退](docs/PORTABLE.md) |
| **配置与规则** | [配置与规则详解](docs/configuration-and-rules.md) · [右键应用管理](docs/menu-apps.md) · [条件表达式](docs/expressions.md) |
| **外观与效率** | [本地图标包](docs/icon-packs.md) · [文件管理工具](docs/file-tools.md) · [菜单场景](docs/scenes.md) · [虚拟文件夹](docs/virtual-folders.md) |
| **性能与开发** | [性能实测与口径](docs/performance.md) · [开发、测试与打包](docs/development.md) |

## 参与贡献

欢迎提交 Issue 和 Pull Request。改动 Rust 代码前请阅读 [开发指南](docs/development.md)，并运行 `cargo fmt --all`、`cargo test --locked --workspace` 与严格 Clippy。涉及菜单行为的改动，请附上真实右键场景或菜单检查器快照说明。

## 开源协议

[MIT License](LICENSE) © 2026 xmtlzzz
