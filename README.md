<p align="center">
  <img src="assets/arem-icon-256.png" width="96" height="96" alt="Arem">
</p>

<h1 align="center">Arem</h1>

<p align="center"><strong>用 Rust 与 GPUI 打造的 Windows 11 轻量自定义右键菜单与可视化编辑器</strong></p>

<p align="center"><a href="https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4"><img src="https://img.shields.io/badge/release-v0.2.4-2ea44f?style=flat-square" height="20" alt="Release v0.2.4"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?style=flat-square&logo=windows11&logoColor=white" height="20" alt="Windows 11 x64"></a> <a href="https://github.com/xmtlzzz/Arem"><img src="https://img.shields.io/badge/Rust-1.100.1%20%2B%20GPUI-CE422B?style=flat-square&logo=rust&logoColor=white" height="20" alt="Rust + GPUI"></a> <a href="https://github.com/xmtlzzz/Arem/actions/workflows/windows.yml"><img src="https://img.shields.io/github/actions/workflow/status/xmtlzzz/Arem/windows.yml?branch=main&style=flat-square&label=CI" height="20" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" height="20" alt="MIT License"></a></p>

<p align="center">简体中文 · <a href="README.en.md">English</a> · <a href="https://xmtlzzz.github.io/Arem/">官网展示页</a></p>

![Arem Studio 可视化编辑器与实时预览](docs/images/arem-studio-zh.png)

<p align="center"><sub>Arem Studio：左边改规则，右边实时预览。菜单检查器可以捕获真实的 Windows 右键菜单，并解释每条规则的命中、覆盖与未命中原因。</sub></p>

Arem 把 Windows 11 右键菜单变成可编排的工作台：把「在终端中打开」置顶，把低频系统命令收进子菜单，或只在选中某类文件时显示自己的工具。你不需要手写 `.nss` 配置，在 Studio 里所见即所得地改完、预览、保存即可。

**v0.2.4** 在找不到配置文件（全新安装）时默认启用 **Win32 原生**渲染器，无需手动切换即可获得低常驻内存与接近原生速度；已有配置沿用原设置，省略 `native_renderer` 的旧文件继续使用 GPUI，可在 Studio 的「系统集成 → 菜单渲染器」随时调整。v0.2.2 独立托盘进程空闲占用 **1.98 MiB** 私有内存，v0.2.4 抑制非搜索弹窗 IME 后关闭回落至 **3.61–3.66 MiB**；打开 Studio 或触发兼容回退时才会按需启动 GPUI。

## 为什么选择 Arem？

| 核心优势 | 说明 |
| --- | --- |
| **可视化 GPUI Studio + 实时预览** | 免手写 `.nss` 配置文件。所见即所得编排、实时预览主题与布局；菜单检查器捕获真实右键菜单，并解释每条规则**命中 / 被覆盖 / 未命中**的原因。 |
| **可选轻量常驻** | Win32 模式的 `arem-runtime.exe` 不链接 Direct3D 或 GPUI。历史样本中，v0.2.1 的 GPUI 进程首次弹出后占用 **94.31 MiB** 私有内存。首次弹出与空闲处于不同阶段，不能直接计算节省比例。 |
| **按需加载子菜单** | v0.2.2 Win32 热复用时，内部显示阶段为 **4.16 ms**。从松开右键到画面变化，标准场景的中位数为 **162.47 ms**，同机 Windows 为 **163.29 ms**，Nilesoft 为 **210.67 ms**。 |
| **非侵入、可秒级回退的安全设计** | 仅写当前用户 `HKCU`，绝不改动 `HKLM` 或禁用第三方插件；按住绕过键、暂停接管、Arem 未启动或进程退出均即时回退 Windows 原生菜单。配置损坏时热重载会拒收，冷启动降级为默认配置。 |
| **完整可扩展规则引擎** | 条件表达式与只读文件探测（UNC 零 SMB 阻塞）、右键应用管理、本地图标包、分文件 TOML 模块（冲突预览 + 一键撤销）、虚拟目录与任务栏空白处菜单。 |

## 能做什么？

| 需求 | Arem 的做法 |
| --- | --- |
| **整理原有菜单** | 按标题、命令动词和父菜单路径匹配系统与第三方命令，支持隐藏、改名、换图标、置顶、置底和分组；动态标题可用 `find` 通配。 |
| **添加自己的工具** | 按文件类型、扩展名和选择数量显示命令；支持启动程序、复制文本、打开网址和执行脚本。 |
| **快速找到命令** | 顶部快捷栏提供剪切、复制、粘贴、重命名、删除和属性；直接键入文字即可搜索子菜单。 |
| **看全长菜单** | 按工作区与缩放比例自动分栏，优先完整展开；仍超高时隐藏滚动条，支持滚轮、上下边缘悬停和键盘翻页。 |
| **调整外观** | 在 Studio 中预览主题、Acrylic 透明度、字体、密度和间距；界面支持简体中文与英文。 |

## 真实工作流

- **把「打开方式」收干净**　只隐藏该子菜单里的 Visual Studio Code，不影响其他位置的同名命令；`parent_path = ["verb:openwith"]` 精确限定作用域。
- **按文件类型给工具**　右键 `report.pdf` 直接复制 `report`；或只在首项是小于 1 KiB 的 TXT 时显示命令，条件写在 `where_expr` 里。
- **调试“为什么这条规则没生效”**　用菜单检查器采集一次真实右键，逐条查看命中顺序、被哪条 Hide 覆盖、以及未命中的具体条件；拖到同级目标项前即可调整顺序。
- **给任务栏加自己的入口**　在 **系统集成 → 任务栏空白处** 开启 `Ctrl + 右键`，再用 `targets = ["taskbar"]` 添加显示设置、终端或任意命令；不需要重启 Explorer。

## 实机性能对比（vs Windows 11 原生 & Nilesoft Shell `1.9.18`）

v0.2.4 新增[提前窗口预热](docs/early-popup-prewarm.md)（标准冷态 P50 降至 **505.73 ms**，仅比原生多 `+2.03 ms`、比 Nilesoft 快 `223.41 ms`）以及可选的[按扩展名自定义首屏与轻图标](docs/file-menu-modes.md)（支持 `:images`/`:archives`/`:documents` 与 `:slow` 会话学习，冷首帧 **23–35 ms**，默认关闭）。下表保留早期 v0.2.2 D-01（239/240 样本）的完整三方基准。

同机、同一隔离目录、同一 `sample.txt`，三款产品交替轮转采样；**保留全部样本，绝不剔除慢样本**。延迟为从松开右键到像素变化的 P50，内存与增量为同一环境的实测值。

![三方延迟对比](docs/images/benchmark-latency.svg)

| 场景（同机 P50） | Arem | Windows 11 原生 | Nilesoft Shell 1.9.18 |
| --- | ---: | ---: | ---: |
| 标准冷态 · 松键→像素 | **536.39 ms** | 518.32 ms | 725.64 ms |
| 标准热复用 · 松键→像素 | **162.47 ms** | 163.29 ms | 210.67 ms |
| 无第三方 COM 冷态 · 松键→像素 | **412.71 ms** | 410.36 ms | 593.19 ms |
| 常驻托盘私有内存 · 冷态 | **1.98 MiB**（0 图形 DLL） | —（随 Explorer） | —（随 Explorer） |
| Explorer 内存增量 · 首次打开 | +8,256 KiB | +8,120 KiB | +11,936 KiB |

![内存与 Wave 1–5 演进](docs/images/benchmark-memory-evolution.svg)

> **如何阅读这些数字。** 延迟来自 D-01 复测（commit `8bf761c`），Explorer 内存增量来自 A-02 基线（`cedb8a7`）首次打开。**层 1** 是 Arem 内部「探测→可见」耗时：冷态 **31.93 ms**（v0.2.4 提前预热后 **25.27 ms**）、热复用 **17.42 ms**（显示阶段 **4.16 ms**）。**层 2** 是用户从松开右键到看到像素变化的完整体感，包含 Windows 自身初始化原生菜单的成本：标准冷态 **536.39 ms**（v0.2.4 预热后 **505.73 ms**），而同机裸 Windows 冷态已需 **518.32 ms**（屏蔽第三方 COM 后 **410.36 ms**），Arem 仅增加约 **18.07 ms**（无第三方 COM 时 **2.35 ms**）。热复用与原生持平，并比 Nilesoft 快 **48.20 ms**。连续 30 次连开后常驻私有内存峰值为 **5.027 MiB**。我们**不会**宣称完整原生菜单的冷态端到端 `< 150 ms`（`23–35 ms` 仅适用于显式开启 `custom_first_extensions` 的自定义首屏模式）。v0.2.4 新配置默认启用 `native_renderer = "enabled"`，旧配置保留原设置，可在 Studio 随时切换；完整口径、限制与原始样本见 [性能报告](docs/performance.md) 和 [Wave 1 基线](docs/baselines/wave1-cedb8a7/)。

D-01 共 **239/240** 个有效样本：标准冷态 15/15、热复用 30/30，无第三方 COM 对照冷态 14/15；所有慢样本保留在原始 CSV 中。测试不修改 `HKLM`，第三方 COM 仅在 `HKCU` 临时屏蔽后恢复。

表内 Explorer 增量是 A-02 的**首次打开**差值；同一基线的 30 次累计增量为 Arem `+14,452 KiB`、原生 `+13,068 KiB`、Nilesoft `+22,896 KiB`。

## 界面与架构一览

<p align="center">
  <img src="docs/images/arem-popup-preview.png" width="760" alt="Arem Acrylic 弹出菜单与浮动展开子菜单">
</p>

<p align="center"><sub>Acrylic 弹出菜单 + 浮动展开子菜单：快捷栏、分组、图标和键盘导航都保持原生手感。</sub></p>

<p align="center">
  <img src="docs/images/architecture-split.svg" width="880" alt="Arem 三二进制架构">
</p>

- **`arem-runtime.exe`**：零图形栈常驻托盘、IPC、配置与规则、任务栏菜单、Win32 原生菜单桥。
- **`arem-app.exe`**：GPUI Studio、实时预览、菜单检查器，以及按需的 `--compat-server` 兼容渲染。
- **`arem_hook.dll`**：Explorer 内的 Rust Shell 扩展，负责 `HMENU` 与懒加载子菜单捕获。

## 安全、可逆、可审计

- **只写当前用户**　注册、经典菜单开关、虚拟文件夹关联都在 `HKCU`；不改 `HKLM`，不卸载或禁用其他右键扩展。
- **随时绕过**　按住 `Win` 或 `Ctrl + Shift` 再右键；也可在 `escape_key` 改为 `shift` / `alt` / `none`。
- **失败即放行**　Arem 未启动、被禁用、DLL 不可用或连续三次弹窗失败时，右键回到 Windows 原生菜单；30 秒后自动重试。
- **干净卸载**　安装包在删除文件前自动执行 `--stop-resident` 与 `--unregister-hook`，并询问是否删除个人配置；便携版可运行 `Update-Arem.ps1 -InstallDir <目录> -Uninstall`。Arem 只还原由它启用且有有效备份的经典菜单设置。

## 设计边界

- Arem 使用**自己的 TOML 格式**，规则设计受 Nilesoft Shell 启发，但**不能直接导入 `.nss` 脚本**；系统集成会提示重叠注册，但不会改动对方。
- Win32 原生渲染器在 v0.2.4 全新配置中默认启用（旧配置保持原设置），可在 Studio 切换「GPUI」「Win32 试用」或「Win32 原生」。原生档覆盖任意本地文件、单个文件夹、本地驱动器、文件夹/桌面空白处与本地多选；透明主题、图标包、虚拟目录、UNC 路径与读屏仍自动交给 `--compat-server`。
- 更新脚本不会定期联网，只在你手动运行时访问正式 Releases。
- **Studio 内手动更新**　在 **系统集成 → 软件更新** 点击「检查更新」时才会访问 GitHub Releases；下载后本地校验 SHA-256、ECDSA P-256 更新签名与 PE 头。已安装版静默原地同步升级并自动重开 Studio，便携版则打开标准安装向导。没有后台轮询。

## 快速开始

> v0.2.4 的安装器、EXE 和 DLL 未签 Windows Authenticode 证书；每个发布包均附带 `.sha256` 与 ECDSA P-256 更新签名（`.sha256.sig`）。运行前请[核对安装包或 ZIP 的 SHA-256 与签名](https://xmtlzzz.github.io/Arem/?lang=zh#verify)。

v0.2.4 起，Studio 与便携更新脚本在联网升级时会使用内置公钥自动验证带版本的包名和摘要签名，缺少或无效签名会中止安装。该更新签名与 Windows Authenticode 相互独立，详见[发布签名流程](docs/release-signing.md)。

1. 从 [Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4) 下载 **`Arem-0.2.4-windows-x64-setup.exe`（推荐）** 并运行。向导默认注册右键菜单 Hook、启用经典菜单并设置登录启动；安装目录位于 `%LOCALAPPDATA%\Programs\Arem`，纯当前用户、不弹 UAC。
   便携用户可下载 `Arem-0.2.4-windows-x64.zip`，解压到固定目录并保持 `arem-app.exe`、`arem-runtime.exe`、`arem_hook.dll` 同目录。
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
| `arem-runtime.exe` | 常驻托盘、IPC、规则与任务栏菜单；零 GPUI / Direct3D。 |
| `arem-app.exe` | Studio、实时预览、菜单检查器，以及按需兼容渲染。 |
| `arem_hook.dll` | Explorer 内的 Shell 扩展，读取原生菜单与懒加载子菜单。 |

### 升级前

- 安装包会先调用 `arem-runtime.exe --stop-resident` 优雅停止旧常驻进程，再覆盖程序文件；配置和图标包不会被覆盖。
- 便携版请保存 Studio 草稿并备份整个 `%APPDATA%\Arem`（含 `imports` 与 `icons`），再用 `Update-Arem.ps1` 或完整解压新包，**三个二进制必须一起替换**，不要新旧混搭。
- 卸载安装包时会自动注销 Hook，并在非静默模式下询问是否删除 `%APPDATA%\Arem`，默认保留。

### 菜单渲染器与维护命令

在 **系统集成 → 菜单渲染器** 可在 `GPUI`、`Win32 试用`、`Win32 原生`（v0.2.4 新配置默认）之间切换并保存。对应配置项为 `[behavior] native_renderer = "off" | "trial_local_files" | "enabled"`。

安装包与卸载器通过 `arem-runtime.exe` 的零图形栈命令完成维护，也可以手动执行：

| 命令 | 用途 |
| --- | --- |
| `--stop-resident` | 向正在监听的常驻实例发送优雅退出请求并等待管道释放；未运行时幂等返回 0。 |
| `--register-hook` | 注册同目录 `arem_hook.dll`（仅 HKCU）。 |
| `--unregister-hook` | 注销 Hook，并按备份还原 Arem 拥有的经典菜单设置。 |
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
