# 快速开始

Arem 面向 **Windows 11 x64**。第一次使用建议先打开 Studio 预览，确认布局和命令无误，再接入文件资源管理器。接入是可逆的：注册只写当前用户 `HKCU`，不改 `HKLM`，也不停用其他右键扩展。

Studio 采用 **5 个空间**布局（`概览 / Overview`、`自定义菜单 / Custom Menu`、`右键整理 / Organize Menu`、`外观主题 / Theme`、`设置与集成 / Settings & Integration`），首次启动提供内置的单屏 **4 步 Onboarding 向导（向导 / Setup Guide）**：固定页眉页脚、实时预览、弹簧进度条、方向切换过渡，并支持 `Esc`、`←`、`→`、`Enter` 键盘导航。向导可跳过，也可稍后从设置重新打开。

> 便携版的升级、回退与登录启动细节见 [PORTABLE.md](PORTABLE.md)。最新版本见 [GitHub Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9)。

## 1. 安装包安装（推荐，v0.2.9）

1. 从 [GitHub Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9) 下载 `Arem-0.2.9-windows-x64-setup.exe` 和对应的 `.sha256` / `.sha256.sig`，先核对哈希与签名。`v0.2.9` 未签 Windows Authenticode 证书，仍使用 ECDSA P-256 更新签名与 SHA-256 校验。
2. 双击安装包。向导为**纯当前用户安装**（`PrivilegesRequired=lowest`），不会弹出 UAC；默认目录是 `%LOCALAPPDATA%\Programs\Arem`。
3. 保持默认勾选 **注册右键菜单 Hook 并启用经典菜单** 与 **登录 Windows 时自动启动**；桌面快捷方式默认不勾选，可按需选择。
4. 安装完成后可直接启动 Arem Studio。安装向导还会提供「立即重启资源管理器」选项，首次安装时建议勾选以立刻加载扩展；首次打开 Studio 时会显示内置的 4 步 Onboarding 向导。

安装包在覆盖升级前会自动执行 `arem-runtime.exe --stop-resident`，避免旧常驻进程占用文件。卸载时先 `--stop-resident`、再 `--unregister-hook`，最后询问是否删除 `%APPDATA%\Arem`（默认**否**，保留个人配置）。

**Studio 内手动更新**：打开 **系统集成 → 软件更新**，点击「检查更新」才会访问 GitHub Releases。发现新版本后，Arem 下载安装包并在本地严格校验 SHA-256、ECDSA P-256 更新签名与 PE 头；已安装版通过静默模式原地同步升级，完成后自动重新打开新版 Studio，便携版则打开标准安装向导让你确认目录。Arem 不会在启动、切页或托盘运行时自动联网。

## 2. 便携版安装（v0.2.9，可选）

1. 从 [GitHub Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.9) 下载 `Arem-0.2.9-windows-x64.zip` 和对应的 `.zip.sha256` / `.zip.sha256.sig`。
2. 解压到固定目录，例如 `D:\Apps\Arem`。不要直接在压缩包里运行，也不要把不同构建的文件混在一起。
3. 让下面三个文件保持同目录。`Update-Arem.ps1` 会按 `SHA256SUMS.txt` 联合核对它们及全部清单文件。

| 文件 | 作用 |
| --- | --- |
| `arem-runtime.exe` | 零 GPUI / 零 Direct3D 的常驻服务：托盘、IPC、设置与模块、任务栏菜单、Win32 原生菜单桥。 |
| `arem-app.exe` | GPUI Studio、实时预览、菜单检查器；也是按需启动的兼容渲染进程（`--compat-server`）。 |
| `arem_hook.dll` | Explorer 进程内的 Rust Shell 扩展；负责读取原生 `HMENU` 和懒加载子菜单。注册后请保持路径不变。 |

4. 双击 `arem-app.exe` 打开 Studio。首次打开可以直接预览菜单，不会自动注册 Shell 扩展。
5. 配置保存在 `%APPDATA%\Arem\config.toml`。同一 Windows 用户的不同副本共用这份配置和常驻实例。

需要升级、回退或彻底卸载时，优先使用随包的 `Update-Arem.ps1`，它会把受管文件移入同级备份目录并保留个人配置。详见 [PORTABLE.md](PORTABLE.md)。

### 登录启动（可选）

从已验证的便携目录运行：

```powershell
.\Update-Arem.ps1 -InstallDir $PWD.Path -Startup Status
```

把 `Status` 改为 `Enable` 或 `Disable`。脚本只使用当前用户的 Run 项，不会自动注册 Explorer 扩展；三件套目录直接注册 `"<目录>\arem-runtime.exe" --runtime`（缺少 `arem-runtime.exe` 的旧单 EXE 目录回退为 `"<目录>\arem-app.exe" --runtime`），`Enable` 会把同一目录已有的旧 `arem-app.exe --runtime` 登录项无缝升级。若同名启动项指向其他路径，脚本会拒绝覆盖或删除；`native_renderer = "off"` 或旧 `arem-app.exe --runtime` 入口启动时仍会自动委托到对应的常驻进程。

## 3. 从源码构建与预览

准备 Git、通过 rustup 安装的 Rust MSVC 工具链，以及 Visual Studio Build Tools 的 **使用 C++ 的桌面开发** 工作负载和 Windows SDK。仓库通过 [`../rust-toolchain.toml`](../rust-toolchain.toml) 固定 **Rust 1.100.1**。

```powershell
git clone https://github.com/xmtlzzz/Arem.git
Set-Location Arem
cargo build --locked --workspace
.\target\debug\arem-app.exe --preview-popup
```

首次预览使用示例文件，不会注册 Shell 扩展。去掉 `--preview-popup` 可打开 Studio。已有常驻实例时，预览和打开 Studio 的请求会交给该实例。

### 命令行速查

| 命令 | 用途 |
| --- | --- |
| `arem-app.exe --preview-popup` | 用示例内容打开一次弹出菜单预览。 |
| `arem-runtime.exe --runtime` | 轻量常驻服务入口，也是新的默认登录启动项；只启动托盘与菜单服务。配置为 `native_renderer = "off"` 且同目录存在 `arem-app.exe` 时会委托给 GPUI 常驻进程。 |
| `arem-app.exe --runtime` | 兼容入口：只启动托盘与菜单服务；启用原生渲染且同目录存在 `arem-runtime.exe` 时会委托给轻量运行时，`native_renderer = "off"` 时留在本进程的 GPUI 常驻模式。 |
| `arem-app.exe --daemon` | `--runtime` 的兼容别名。 |
| `arem-app.exe --edit` | 单独启动 Studio，保存时尝试通知常驻服务重载；不持有右键采集服务。 |
| `arem-app.exe --menu-timings` | 查询常驻实例最近一次分段耗时及最近 128 次有效样本的中位数 / P95，不打开 Studio。 |
| `arem-app.exe --check-config <config.toml>` | 离线解析主配置和已启用模块；退出码 `0` 成功、`1` 读取失败、`2` 参数错误。不执行命令，也不验证程序是否安装。 |
| `arem-app.exe --convert-nss <file.nss>` | 离线把 Nilesoft Shell `.nss` 尽力转换为 Arem TOML 片段：TOML 写到标准输出，摘要与结构化警告写到标准错误；退出码 `0` 成功、`1` 读取/解析失败、`2` 参数错误或输入超过 256 KiB。不启动 GUI、不执行命令、不改配置。 |
| `arem-app.exe --compat-server` | 内部兼容渲染入口，由常驻运行时按需拉起，通常无需手动执行；响应 `StopResident` / `ReloadConfig`，随常驻进程退出，空闲零轮询且不重复挂载任务栏 Hook。 |
| `arem-runtime.exe --stop-resident` | 向正在监听的常驻实例发送优雅退出请求，同时停止按需拉起的 `--compat-server` 并等待命名管道释放；未运行时幂等返回 `0`。安装/升级/卸载器使用。 |
| `arem-runtime.exe --register-hook` | 注册同目录 `arem_hook.dll`（仅 HKCU）。 |
| `arem-runtime.exe --unregister-hook` | 注销 Hook，并按备份还原 Arem 拥有的经典菜单设置。 |
| `arem-runtime.exe --cleanup` | 一键注销 Hook、移除 Arem 登录启动项、停止常驻进程、重启资源管理器，并报告旧 `arem_hook.dll` 是否仍被占用。 |
| `arem-runtime.exe --enable-classic-menu` / `--disable-classic-menu` | 切换 Windows 11 经典右键菜单。 |
| `arem-runtime.exe --restart-explorer` | 显式重启资源管理器以加载或卸载 DLL。 |

`--check-config` 示例：

```powershell
.\target\debug\arem-app.exe --check-config "$env:APPDATA\Arem\config.toml"
```

在自定义菜单里编写 `shell_command` 时，脚本会注入 `AREM_SEL_*` 环境变量，并可使用 `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` / `@sel.path_cmd` / `@sel.dir_cmd` 安全引用模板；完整变量列表、与 `launch` 的差异及示例见 [配置与规则详解](configuration-and-rules.md)。

## 4. 接入文件资源管理器

> **重启资源管理器前请先完成文件操作。** 重启会让任务栏短暂消失，也可能关闭已打开的文件夹窗口。

1. 将同一次构建生成的 `arem-app.exe`、`arem-runtime.exe` 和 `arem_hook.dll` 放在同一个固定目录，从该目录打开 Arem Studio。
2. 打开 **系统集成（System Integration）**，确认已检测到 DLL，且命名管道正在监听（管道使用仅当前用户可访问的 DACL）。
3. 若 Windows 11 经典菜单尚未启用，点击 **启用经典菜单（Enable Classic Menu）**；再点击 **注册 Hook（Register Hook）**，确认 **启用 Arem（Enable Arem）** 已开启。
4. 确认文件操作已经结束后，点击 **重启资源管理器（Restart Explorer）**。在文件资源管理器里右键一个文件，检查菜单和快捷栏。

### 临时绕过与暂停接管

- 按住 `Win` 或 `Ctrl + Shift` 再右键，交回原有菜单。也可以在 `[behavior]` 中把 `escape_key` 设为 `"win"`、`"ctrl_shift"`、`"shift"`、`"alt"` 或 `"none"`。原生绕过键优先于菜单场景的 Shift 行为。
- 其他已安装的菜单扩展仍可能生效；Arem 只负责自己不接管。
- 在 **系统集成** 关闭 **启用 Arem**，或把配置顶层设为 `enabled = false`，即可暂停接管。Arem 未启动、被禁用或无法连接时同样放行。

### 停用、卸载与经典菜单还原

安装包卸载会在删除文件前依次执行 `arem-runtime.exe --stop-resident` 与 `--unregister-hook`，因此不会与运行中的常驻进程或 Explorer 中的旧 DLL 冲突；随后在非静默模式下询问是否删除 `%APPDATA%\Arem`，默认保留。

便携版在删除或移动 DLL 之前：先用 `.\Update-Arem.ps1 -InstallDir $PWD.Path -Startup Disable` 禁用本路径的登录启动；再到 **系统集成** 点击 **注销并清理 Hook（Unregister Hook）**；然后在没有文件操作时重启资源管理器，最后从托盘退出 Arem。启用过虚拟文件夹的，停用该项或注销 Hook 都会移除对应的 Folder 关联。

注册、经典菜单开关和虚拟文件夹关联都只影响当前用户。Arem 只会还原**由它启用、有有效备份、且此后未被改动**的经典菜单设置；不会覆盖用户或其他工具后来做的修改。卸载时也可以执行随包的 `Update-Arem.ps1 -InstallDir <目录> -Uninstall`，脚本只移走清单内的程序文件，保留个人配置和其他文件。

### 从 Nilesoft Shell `.nss` 迁移（尽力而为）

在 **系统集成 → 导入** 面板把 `.nss` 文本粘贴到导入文本框，点击 **从 .nss 转换 / Convert .nss**。转换结果会写回文本框并进入片段导入预览；界面列出转换的自定义菜单项/原生规则数量与**结构化警告**（原文件行号、警告代码、说明；超过三条时提示剩余数量），冲突项自动跳过。核对预览并应用后，可使用 **一键撤销上次导入** 恢复转换前的草稿；转换本身不会执行 `.nss` 中的命令，也不会修改 Nilesoft 安装或磁盘配置。

离线环境也可运行 `arem-app.exe --convert-nss <file.nss> > converted.toml`：TOML 输出到标准输出，摘要与警告输出到标准错误。输入必须是 UTF-8 普通文件且不超过 256 KiB，嵌套深度上限 8、最多 256 条规则。迁移只覆盖常见语法，无法映射的属性、条件、模板或图标会以警告列出，需人工核对后再保存；不要把它当作完整的 Nilesoft 兼容层。

## 5. 菜单渲染器：GPUI / Win32 试用 / Win32 原生

> **自 v0.2.4 起**在找不到配置文件时默认选择 Win32 原生，v0.2.5、v0.2.6、v0.2.8 与 v0.2.9 延续该默认。已有配置沿用原设置，省略 `native_renderer` 的旧文件继续使用 GPUI。手动删除配置文件后，下次加载会使用新默认值。在 Studio 选择恢复默认设置也会将草稿切换至 Win32 原生，保存后生效。

在 **系统集成 → 菜单渲染器** 可在三档之间切换，保存后在同一个常驻实例中生效：

| 档位 | 配置值 | 覆盖范围 |
| --- | --- | --- |
| GPUI（旧配置默认） | `off` | 始终使用 `arem-app.exe` 的 GPUI 渲染路径。 |
| Win32 试用 | `trial_local_files` | 单个本地 `.txt`、单个本地常规文件夹及任务栏菜单；其他场景展示前回退 GPUI。 |
| Win32 原生（自 v0.2.4 起新配置默认） | `enabled` | 任意后缀单文件、单个目录、本地多选（文件/目录/混合）、本地驱动器、文件夹空白处、桌面空白处、任务栏、虚拟目录、词法校验的 UNC 路径、本地图标包、透明/Acrylic/Mica 主题与不透明度低于 1；实时响应 `WM_SETTINGCHANGE` 刷新系统字体。 |

也可以直接编辑：

```toml
[behavior]
native_renderer = "enabled" # "off" | "trial_local_files" | "enabled"
```

`trial_local_files` 与 `enabled` 共用全部展示前安全门禁。Win32 原生渲染器支持本地图标包（SVG/PNG/ICO）、透明背景、Acrylic/Mica/透明主题与不透明度低于 1，也支持虚拟目录与经词法校验的 UNC 路径；这些能力都不会触发 `--compat-server` 回退。当前回退规则：

- `enabled` 档仅在**屏幕阅读器激活**（`SPI_GETSCREENREADER`）时于展示前回退到 `arem-app.exe --compat-server`，由 GPUI + AccessKit 提供完整 UIA；
- 设备路径、相对路径、格式错误的 UNC/路径等 `enabled` 不支持的场景保留 GPUI 回退；`trial_local_files` 仍只覆盖单个本地 `.txt`、单个本地常规文件夹与任务栏，其余场景按需回退；
- 原生绘制初始化失败时在展示前回退并保留原首屏截止时间；超时则放行系统原生菜单；已经展示或已经执行的菜单不会重放，也不再把已展示的菜单改用 GPUI 重绘。

Win32 路径同样遵守快捷键、快捷栏、禁用项和主题；回退时由兼容渲染进程复用同一份 `MenuView` 解析树，命令语义不变。详见 [原生菜单架构](native-menu-architecture.md) 与 [渲染契约](native-menu-contract.md)。

## 6. 文件菜单加速（可选）

如果常用的是 Arem 自定义命令，可只对常用文件类型或文件夹启用「自定义优先」首屏，跳过每次右键等待 Explorer 构建完整系统菜单的过程。该功能默认关闭；显式启用后，完整系统菜单仍可按需展开。

### 在 Studio 中配置

1. 打开 **Studio → 系统集成 → 文件菜单加速**。
2. 一键勾选内置分组：`:documents`（文档）、`:images`（图片）、`:archives`（压缩包）、`:folders`（普通本地文件夹）、`:multi`（多选）与 `:slow`（本会话慢菜单自动学习）；也可在输入框中填写自定义扩展名（支持逗号、分号、空格或换行分隔，保留 `:token`，大小写不敏感去重）。
3. 下方高级区域默认折叠、可手动展开；通过 Studio 搜索跳转到该设置区时会自动展开，可继续配置 `fast_menu_extensions`（快速菜单）与 `light_icon_extensions`（轻量图标）。两者需要 Win32 原生渲染器（`native_renderer = "enabled"`）并启用系统原生菜单项（`show_native_items = true`）；同一扩展名同时出现在 `custom_first_extensions` 与 `fast_menu_extensions` 时，以 `custom_first_extensions` 为准。
4. 保存配置后生效，无需重启资源管理器。

也可以在 Studio 搜索框输入「文件菜单加速」「自定义优先」「快速菜单」「轻量图标」「多选」「custom_first」「fast_menu」「light_icon」「:folders」「:multi」「:slow」等中英文关键词，直接跳转到该设置区。

### 自定义优先首屏与 `:folders` / `:multi` 安全规则

- 命中配置的单个本地文件或单个本地固定磁盘常规文件夹时，首屏只显示匹配的自定义命令与本地化的「**完整菜单 / Full menu**」入口；点击该入口或按住 `Shift` 再右键才会请求 Explorer 构建完整系统菜单，点击后的构建等待不计入首屏延迟。
- 右键前指针需在目标上停稳；v0.2.5 于 2026-12-20 实测使用 **220 ms** 悬停等待，自定义优先冷/热首屏 P50 为 **24.20 / 22.36 ms**（热开最慢一次 49.76 ms 保留披露）。首屏展示内容与完整菜单不同，常用系统操作会多一次点击，详见 [性能实测与口径](performance.md)。
- `:folders` 只匹配**单个选中的本地固定磁盘常规文件夹**，且要求存在适用于文件夹的已启用自定义命令；它不会匹配文件，也不会被 `:images` 等文件组或逐个扩展名替代。空白处、桌面、盘符根目录、多选、混合选区、相对路径或带 `..` 的路径、UNC 路径、快捷方式（`.lnk` / `.url` / `.pif`）、重解析点/符号链接/联接、脱机项、设备与虚拟目录均跳过；不会为空白区域提前拦截或合成右键菜单。
- 文件与文件夹分别匹配：配置 `:folders` 不会让 TXT、ZIP 等文件进入自定义首屏；配置 `:archives` 或逐个扩展名也不会让名为 `folder.zip`、`folder.txt` 的真实文件夹进入自定义首屏。
- `:multi` 默认关闭，显式勾选/配置后仅对 **2–64 个经核实的同一父目录本地固定磁盘常规文件/文件夹**启用自定义首屏，要求存在适用于多选上下文的已启用自定义命令；跳过 UNC、相对/空白路径、快捷方式（`.lnk` / `.url` / `.pif`）、重解析点/符号链接/联接、脱机/设备项、不匹配的 Shell 属性/命中项以及混入非法项的选区。第一屏只显示匹配的自定义命令与本地化「完整菜单 / Full menu」入口，点击该入口或按住 `Shift` 右键回到原流程；自定义命令为空或显示失败时沿用原右键流程。`:slow` 永不学习多选，即使同时配置 `[":slow", ":multi"]` 也不会记录多选扩展名。
- `:slow` 只在发现某扩展名的完整菜单等待达到 200 ms 后，于本次会话中记住该类型并优先展示自定义首屏；只学习单个文件操作，文件夹、多选与不合法目标不会被学习。最多记住 16 个扩展名，不写入配置，成功重载配置或重启 Arem 后清空。
- 多标签 Explorer 通过 **STA 活动视图匹配** 定位当前标签页，容忍 **±4 px** 指针抖动；COM 在首次探测 Explorer 视图时才懒初始化，空闲 **5 秒**后释放，指针离开 Explorer 后 **250 ms** 退避，后台空闲常驻降至 **2.23–2.27 MiB / 185 句柄**（v0.2.4 为 3.01 MiB / 240 句柄）。

完整字段、各模式权衡与历史实测见 [文件菜单模式](file-menu-modes.md)；`fast_menu_extensions`、`light_icon_extensions` 与安全 `shell_command` 模板见 [配置与规则详解](configuration-and-rules.md)。

## 7. 可选：任务栏空白处菜单

该功能默认关闭，由常驻应用独立提供，不依赖 Explorer DLL，切换时**无需重启资源管理器**。

1. 打开 **系统集成 → 任务栏空白处（Empty taskbar space）**。
2. 选择 **关闭**、**Ctrl + 右键** 或 **右键**，保存配置。对应 `[behavior]` 的 `taskbar_menu = "off" | "ctrl_right_click" | "right_click"`。
3. 鼠标移到任务栏空白处，短暂停留后右键。按住 `Ctrl + Shift` 可使用原有菜单；退出 Arem 或暂停接管即可停用。

菜单包含常用应用、**窗口**管理、Windows 设置、Arem Studio、任务管理器和任务栏设置。**窗口**子菜单可切换桌面、全部最小化、撤销全部最小化、层叠、堆叠或并排显示。排列会改变桌面上多个窗口的位置，可能影响其他屏幕；「撤销全部最小化」只撤销上一次全部最小化，不会撤销层叠或并排布局。

只有 Windows 能确认空白位置时才接管。任务栏按钮、通知区域、移入后立即点击、自动隐藏的任务栏以及部分系统版本可能仍显示原菜单。

### 添加自己的任务栏命令

在 **自定义菜单** 中把顶层项目的目标设为 **任务栏**，或直接写：

```toml
[[items]]
id = "taskbar-display-settings"
title = "显示设置"
icon = "settings"
condition = { targets = ["taskbar"] }
action = { type = "open_url", url = "ms-settings:display" }
```

在右侧选择 **任务栏** 预览。任务栏没有文件选区，普通文件菜单的「全部」项目不会自动加入；任务栏子菜单中的子项可以沿用默认目标设置。

需要多组修饰键菜单时，可启用 `[behavior] taskbar_modifier_groups = true`：按住 `Shift` 打开 Windows 窗口组，按住 `Alt` 打开系统位置组，在「右键」模式下按住 `Ctrl` 打开管理工具组。配置的 `escape_key` 始终优先，不会被这些分组抢走。

## 下一步

- [配置与规则详解](configuration-and-rules.md)
- [性能实测与口径](performance.md)
- [便携版升级与回退](PORTABLE.md)
- [开发、测试与打包](development.md)
- [打包与分发（Winget / Scoop / 签名）](packaging.md)
