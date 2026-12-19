# 快速开始

Arem 面向 **Windows 11 x64**。第一次使用建议先打开 Studio 预览，确认布局和命令无误，再接入文件资源管理器。接入是可逆的：注册只写当前用户 `HKCU`，不改 `HKLM`，也不停用其他右键扩展。

> 便携版的升级、回退与登录启动细节见 [PORTABLE.md](PORTABLE.md)。最新版本见 [GitHub Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4)。

## 1. 安装包安装（推荐，v0.2.4）

1. 从 [GitHub Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4) 下载 `Arem-0.2.4-windows-x64-setup.exe` 和对应的 `.sha256` / `.sha256.sig`，先核对哈希与签名。
2. 双击安装包。向导为**纯当前用户安装**（`PrivilegesRequired=lowest`），不会弹出 UAC；默认目录是 `%LOCALAPPDATA%\Programs\Arem`。
3. 保持默认勾选 **注册右键菜单 Hook 并启用经典菜单** 与 **登录 Windows 时自动启动**；桌面快捷方式默认不勾选，可按需选择。
4. 安装完成后可直接启动 Arem Studio。向导还会提供「立即重启资源管理器」选项，首次安装时建议勾选以立刻加载扩展。

安装包在覆盖升级前会自动执行 `arem-runtime.exe --stop-resident`，避免旧常驻进程占用文件。卸载时先 `--stop-resident`、再 `--unregister-hook`，最后询问是否删除 `%APPDATA%\Arem`（默认**否**，保留个人配置）。

**Studio 内手动更新**：打开 **系统集成 → 软件更新**，点击「检查更新」才会访问 GitHub Releases。发现新版本后，Arem 下载安装包并在本地严格校验 SHA-256、ECDSA P-256 更新签名与 PE 头；已安装版通过静默模式原地同步升级，完成后自动重新打开新版 Studio，便携版则打开标准安装向导让你确认目录。Arem 不会在启动、切页或托盘运行时自动联网。

## 2. 便携版安装（v0.2.4，可选）

1. 从 [GitHub Releases](https://github.com/xmtlzzz/Arem/releases/tag/v0.2.4) 下载 `Arem-0.2.4-windows-x64.zip` 和对应的 `.zip.sha256` / `.zip.sha256.sig`。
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

把 `Status` 改为 `Enable` 或 `Disable`。脚本只使用当前用户的 Run 项，不会自动注册 Explorer 扩展；若同名启动项指向其他路径，脚本会拒绝覆盖。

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
| `arem-app.exe --runtime` | 只启动托盘与菜单服务；首次探测时才准备图形窗口。启用原生渲染且同目录存在 `arem-runtime.exe` 时会委托给轻量运行时。 |
| `arem-app.exe --daemon` | `--runtime` 的兼容别名。 |
| `arem-app.exe --edit` | 单独启动 Studio，保存时尝试通知常驻服务重载；不持有右键采集服务。 |
| `arem-app.exe --menu-timings` | 查询常驻实例最近一次分段耗时及最近 128 次有效样本的中位数 / P95，不打开 Studio。 |
| `arem-app.exe --check-config <config.toml>` | 离线解析主配置和已启用模块；退出码 `0` 成功、`1` 读取失败、`2` 参数错误。不执行命令，也不验证程序是否安装。 |
| `arem-app.exe --compat-server` | 内部兼容渲染入口，由常驻运行时按需拉起，通常无需手动执行。 |
| `arem-runtime.exe --stop-resident` | 向正在监听的常驻实例发送优雅退出请求并等待命名管道释放；未运行时幂等返回 `0`。安装/升级/卸载器使用。 |
| `arem-runtime.exe --register-hook` | 注册同目录 `arem_hook.dll`（仅 HKCU）。 |
| `arem-runtime.exe --unregister-hook` | 注销 Hook，并按备份还原 Arem 拥有的经典菜单设置。 |
| `arem-runtime.exe --enable-classic-menu` / `--disable-classic-menu` | 切换 Windows 11 经典右键菜单。 |
| `arem-runtime.exe --restart-explorer` | 显式重启资源管理器以加载或卸载 DLL。 |

`--check-config` 示例：

```powershell
.\target\debug\arem-app.exe --check-config "$env:APPDATA\Arem\config.toml"
```

## 4. 接入文件资源管理器

> **重启资源管理器前请先完成文件操作。** 重启会让任务栏短暂消失，也可能关闭已打开的文件夹窗口。

1. 将同一次构建生成的 `arem-app.exe`、`arem-runtime.exe` 和 `arem_hook.dll` 放在同一个固定目录，从该目录打开 Arem Studio。
2. 打开 **系统集成（System Integration）**，确认已检测到 DLL，且命名管道正在监听。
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

## 5. 菜单渲染器：GPUI / Win32 试用 / Win32 原生

> **v0.2.4 起**在找不到配置文件时默认选择 Win32 原生。已有配置沿用原设置，省略 `native_renderer` 的旧文件继续使用 GPUI。手动删除配置文件后，下次加载会使用新默认值。在 Studio 选择恢复默认设置也会将草稿切换至 Win32 原生，保存后生效。

在 **系统集成 → 菜单渲染器** 可在三档之间切换，保存后在同一个常驻实例中生效：

| 档位 | 配置值 | 覆盖范围 |
| --- | --- | --- |
| GPUI（旧配置默认） | `off` | 始终使用 `arem-app.exe` 的 GPUI 渲染路径。 |
| Win32 试用 | `trial_local_files` | 单个本地 `.txt`、单个本地文件夹及任务栏菜单。 |
| Win32 原生（v0.2.4 新配置默认） | `enabled` | 任意后缀单文件、单个目录、本地多选（文件/目录/混合）、本地驱动器、文件夹空白处、桌面空白处及任务栏。 |

也可以直接编辑：

```toml
[behavior]
native_renderer = "enabled" # "off" | "trial_local_files" | "enabled"
```

`trial_local_files` 与 `enabled` 共用全部展示前安全门禁。以下情况会自动回退到 `arem-app.exe --compat-server`，无需手动切换：

- 虚拟目录，或任何 UNC / 非本地盘符 / 相对路径；
- 本地图标包、透明背景或透明主题、非不透明窗口；
- 屏幕阅读器开启，或系统主题无法由 Win32 路径正确呈现；
- 进程内菜单检查器已武装，或常驻运行时无法确认原生绘制条件。

Win32 路径同样遵守快捷键、快捷栏、禁用项和主题；回退时由兼容渲染进程复用同一份 `MenuView` 解析树，命令语义不变。详见 [原生菜单架构](native-menu-architecture.md) 与 [渲染契约](native-menu-contract.md)。

## 6. 可选：任务栏空白处菜单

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
