<p align="center">
  <img src="assets/arem-app.png" width="108" height="108" alt="Arem 蟹钳图标">
</p>
<h1 align="center">Arem</h1>
<p align="center">
  用 Rust 和 GPUI 打造的 Windows 11 右键菜单与可视化编辑器
</p>
<p align="center">
  简体中文 · <a href="README.en.md">English</a> · <a href="LICENSE">MIT License</a>
</p>

Arem 让你在文件资源管理器里按自己的习惯安排右键菜单。把常用的「在终端中打开」放到顶部，将不常用的系统命令收进子菜单，或者只在选中某类文件时显示自己的工具。在 **Arem Studio** 里改规则、看预览，满意后保存即可应用。

项目面向 **Windows 11 x64**。[下载便携版](https://github.com/xmtlzzz/Arem/releases/latest) · [安装、升级和卸载](docs/PORTABLE.md) · [v0.2.0 更新说明](docs/phase-19-25-review.md)。接入资源管理器需要手动启用。

新版支持[本地图标包](docs/icon-packs.md)、[原生命令识别](docs/native-identities.md)、[条件表达式](docs/expressions.md)和[文件管理工具](docs/file-tools.md)。可以先在 Studio 预览，保存后应用。

主分支 0.2.2 新增[右键应用管理](docs/menu-apps.md)。在 Studio 按文件、桌面或系统新建分类，搜索和隐藏应用菜单项。设置只影响 Arem，随时可以恢复。另见[轻量化实测与构建说明](docs/phase-27-31-review.md)和[首次右键性能对照](docs/cold-start.md)。

0.2.1 增加[虚拟文件夹规则与预览](docs/virtual-folders.md)。主菜单首次打开只创建一个窗口，首次展开子菜单时才创建并缓存第二个窗口。便携版使用面向体积的编译和压缩设置。

## 能做什么

| 需求 | Arem 的做法 |
| --- | --- |
| 整理原有菜单 | 按标题、命令动词和父菜单路径匹配系统与第三方命令，支持隐藏、改名、换图标、置顶、置底和分组 |
| 添加自己的工具 | 根据文件类型、扩展名和选择数量显示命令。支持启动程序、复制文本、打开网址和执行脚本 |
| 快速找到命令 | 顶部快捷栏提供剪切、复制、粘贴、重命名、删除和属性。键入文字即可搜索子菜单中的命令 |
| 看全长菜单 | 按工作区和缩放比例调整布局，优先完整展开。仍超高时隐藏滚动条，支持滚轮、上下边缘悬停和键盘翻页 |
| 调整外观 | 在 Studio 中预览主题、透明度、字体和间距，界面支持简体中文与英文 |

## 快速新建

在 Studio 的 **自定义菜单 → 快速添加模板** 点击「快速新建」。预览会切到空白处。保存后在文件夹或桌面空白处右键，可按日期、时间戳或 GUID 建文件夹，也可创建 TXT、Markdown、JSON、XML 和 HTML 文件。重名会自动编号。进入子菜单即可修改每项的名称模板和初始内容，详见[快速新建示例](docs/phase-10-create.md)。

## 复制工具、常用位置和动态目录

在 **自定义菜单 → 快速添加模板** 中按需添加并保存。旧配置不会自动插入新入口。

- **复制工具** 会根据选区切换。多选时可按行复制路径、去重后的所在目录、文件 URI 或 Markdown 链接。空白处可复制当前目录和上级目录。
- **常用位置** 包含下载、最近使用的项目、回收站等 9 个位置和 4 个系统设置入口。可逐项编辑或删减。
- **动态目录** 在后台读取本地固定磁盘，最多展开三级，每个目录最多显示 32 个子目录。首项打开所在目录，未展开的子目录可直接打开。点击「刷新目录预览」可手动更新。

详见[第十一至十三阶段实测与 Nilesoft Shell 对照](docs/phase-11-13-review.md)、[性能基准](docs/bench.md)和[便携包升级与回退](docs/PORTABLE.md)。

## 场景、检查和恢复

- **自定义菜单 → 菜单场景** 可选择自动、开发、日常或极简。自动模式按所选文件的扩展名分组，按住 Shift 临时查看原布局。原生绕过键优先。升级默认不改变布局。[场景说明](docs/scenes.md)
- **原生菜单规则 → 智能规则检查** 查找重复、冲突、被覆盖的规则和明确缺失的本地程序。先在菜单检查器采集一次，还能看到本次未匹配的规则和疑似残留项。
- **系统集成** 可撤销、重做、对比、恢复和导出配置。菜单响应时间按阶段列出中位数和 P95。连续三次弹窗显示失败时，文件右键暂时放行给 Windows，30 秒后自动允许重试。[第十五至十七阶段说明与验证](docs/phase-15-17-review.md)

## 文件管理与条件表达式

在 **自定义菜单 → 快速添加模板 → 文件管理** 中添加改扩展名、批量添加前缀和反选。前两项会先列出改名清单，确认后才写入。反选要求资源管理器加载新版扩展并提供原始视图。参见[文件管理与回滚限制](docs/file-tools.md)。

菜单条件和标题可引用本地文件的大小、属性和修改时间。例如，条件 `has_ext('txt') && defined(sel.size) && sel.size < 1024` 只匹配首项为小于 1 KiB 的 TXT。用 `@expr(if(sel.readonly, '只读', '普通'))` 插入条件文本。详见[表达式与缺失值](docs/expressions.md)。

真实长菜单会按工作区自动分栏，放不下时保留滚轮和边缘滚动。纯托盘启动时按需创建菜单窗口。参见[第十四阶段实测与 Nilesoft 对照](docs/phase-14-review.md)。

## 整理真实右键菜单

在 Studio 的 **菜单检查器** 点击「读取下一次右键」，60 秒内对资源管理器里的文件、文件夹或空白处右键。展开要检查的子菜单，再按 Esc 关闭。回到 Studio 可以按标题或命令筛选，点选条目查看原始路径、识别结果和命中规则。可以直接隐藏、改名、换图标、分组、置顶或置底，也可以拖到同一父菜单、同一区段的目标项前。左侧保留原始顺序，右侧预览草稿，保存后生效。

检查器只记录一次，不主动展开第三方菜单。快照包含所选路径和菜单内容，限当前 Studio 窗口使用，可随时清除。快照预览不能执行命令。保存规则时会写入所选标题、动词和父菜单匹配条件，请检查标题中是否含个人信息。

在 **原生菜单规则** 打开「精简菜单」可收起快捷栏已唯一绑定的根命令。禁用、同名冲突、改名或已分组的命令会保留，精简的条目仍可搜索。新预设默认启用，旧配置保留原有布局。「收纳低频系统命令」会添加六条可单独调整的根菜单分组规则。

在 **原生菜单规则 → 常用规则** 点击「按类别收纳第三方命令」，预览后保存，即可把常见的压缩、编辑器、传输与云盘、安全和开发命令放入子菜单。每组可单独修改或关闭。标题随文件名变化时，可以用 `find` 匹配。详见[分组、通配符与扩展共存检查](docs/phase-8-9-review.md)。

## 从源码运行

准备好 Git、通过 rustup 安装的 Rust MSVC 工具链，以及 Visual Studio Build Tools 的「使用 C++ 的桌面开发」工作负载和 Windows SDK。仓库通过 [rust-toolchain.toml](rust-toolchain.toml) 指定 Rust 1.100.1。

在 PowerShell 中运行以下命令。

```powershell
git clone https://github.com/xmtlzzz/Arem.git
Set-Location Arem
cargo build --locked --workspace
.\target\debug\arem-app.exe --preview-popup
```

首次预览使用示例文件，不会自动注册 Shell 扩展。去掉 `--preview-popup` 可打开 Studio，使用 `--daemon` 可仅在托盘运行。已有常驻实例时，预览和打开 Studio 的请求会交给该实例。

在 PowerShell 中运行 `.\target\debug\arem-app.exe --menu-timings | Out-String` 可直接读取常驻实例的[菜单耗时](docs/phase-18-review.md)，无需打开 Studio。关闭菜单后再查看，输出包含最近一次显示的分段耗时和最近 128 次有效样本的中位数与 P95。

## 接入资源管理器

> **重启资源管理器前请先完成文件操作。** 重启会让任务栏短暂消失，也可能关闭已打开的文件夹窗口。

1. 将同一次构建生成的 `arem-app.exe` 和 `arem_hook.dll` 放在同一个固定目录，从该目录打开 Arem Studio。注册后请保持 DLL 路径不变。
2. 打开 **系统集成**，确认检测到 DLL，命名管道正在监听。
3. 若 Windows 11 经典菜单尚未启用，点击 **启用经典菜单**。再点击 **注册 Hook**，确认 **启用 Arem** 已开启。
4. 确认文件操作已经结束后，点击 **重启资源管理器**。在文件资源管理器里右键一个文件，检查菜单和快捷栏。

**临时绕过**　按住 `Win` 或 `Ctrl + Shift` 再右键，交回原有菜单。其他已安装的菜单扩展仍可能生效。Arem 未启动、被禁用或无法连接时也会放行。

**停用和卸载**　在删除或移动 DLL 之前，先到 **系统集成** 点击 **注销并清理 Hook**，然后在没有文件操作时重启资源管理器，退出托盘应用。注册和经典菜单开关仅影响当前用户。Arem 只会还原由它启用、有有效备份且此后未被改动的经典菜单设置。

## 任务栏空白处菜单

在 Studio 的 **系统集成 → 任务栏空白处** 选择「关闭」「Ctrl + 右键」或「右键」，再保存配置。默认关闭。此功能由常驻应用提供，独立于文件右键扩展，切换时无需重启 Explorer。退出 Arem 或暂停接管即可停用。

鼠标移到任务栏空白处，短暂停留后右键。菜单包含常用应用、窗口管理、Windows 设置、Arem Studio、任务管理器和任务栏设置。按住 **Ctrl + Shift** 再右键可使用原有菜单。只有 Windows 能确认空白位置时才接管，移入后立即点击、自动隐藏的任务栏和不同版本的任务栏可能仍显示原菜单。

「窗口」可以切换桌面、全部最小化、撤销全部最小化、层叠、堆叠或并排显示。排列会改变桌面上多个窗口的位置，可能影响其他屏幕。「撤销全部最小化」仅撤销上次全部最小化。

在「自定义菜单」中将顶层项目的目标设为「任务栏」，即可增加命令。在右侧选择「任务栏」预览。任务栏没有文件选择，普通文件菜单的「全部」项目不会自动加入。任务栏子菜单中的子项可以沿用默认的目标设置。

## 配置示例

Studio 的 **保存配置** 会将设置写入 `%APPDATA%\Arem\config.toml`。手动编辑前请先保存草稿，编辑完成后使用 **重新加载配置**。配置可以启动外部程序或执行脚本，请先检查来源和内容。

### 分文件管理菜单

在 **系统集成 → 菜单模块** 点击「创建批量复制示例」。Studio 会创建 [batch-copy.toml](examples/batch-copy.toml) 并将引用加入草稿。如果文件已存在，直接输入文件名并点击「添加模块」。切换到「多项」预览，展开「批量复制」，确认后保存。单选时这组命令会自动隐藏。

模块放在 `%APPDATA%\Arem\imports`。可以在 Studio 启用、停用或移除引用，也可以在主配置中添加以下内容。外部修改模块后先点「刷新模块」核对草稿。保存和导出主配置时只保留引用，迁移时请一起复制 `imports` 目录。仅加载可信模块。

```toml
[[imports]]
file = "batch-copy.toml"
enabled = true
```

支持 `[[items]]` 及其子项和 `[[native_rules]]`。模块按声明顺序追加到主配置之后，不允许递归导入。详见[模块示例、限制与检查命令](docs/phase-7-modules.md)。

### 复制不含扩展名的文件名

下面的命令只在单选文件时显示。右键 `report.pdf` 并点击它，剪贴板中就会得到 `report`。

```toml
[[items]]
id = "copy-file-stem"
title = "复制文件名（不含扩展名）"
position = "top"
condition = { targets = ["file"], selection = "single" }
action = { type = "copy_text", template = "@sel.stem" }
```

### 只隐藏指定子菜单内的命令

这条规则隐藏「打开方式」中的 Visual Studio Code，其他位置的同名命令仍会保留。

```toml
[[native_rules]]
id = "hide-vscode-under-open-with"
title = "Visual Studio Code"
parent_path = ["verb:openwith"]
operation = { type = "hide" }
```

把示例作为新的数组项合并到现有配置，确保每条规则的 `id` 唯一。若配置里已有 `items = []` 或 `native_rules = []`，请先移除对应的空数组声明。

- `parent_path` 从外到内填写原始菜单标题或 `verb:名称`。省略时匹配所有层级，`[]` 仅匹配根菜单。Studio 中对应的写法为留空或单独填写 `/`。
- `@sel.path`、`@sel.paths`、`@sel.dir` 和 `@sel.count` 分别代表第一个选中路径、全部选中路径、当前目录和选择数量。更多用法见[内置菜单](crates/arem-core/src/presets.rs)。
- 如需排除特定窗口，在 **系统集成** 填写进程文件名或顶层窗口类名，每行一项。当前宿主只有 `explorer.exe`，排除它会放行所有菜单。
- `sel.is_unc` 表示所有选中路径均为 UNC，`sel.has_unc` 表示至少有一项为 UNC。右键空白处时检查当前目录。`@sel.root` 取首项或当前目录的盘符根、共享根。映射盘按盘符处理。

### 按选择条件整理原生菜单

在 **原生菜单规则** 或 **菜单检查器** 的规则详情里，可以限制目标类型、选择数量、扩展名、Shift 和 `where` 表达式。条件共同生效。比如选择「同扩展名多选」，扩展名填 `jpg, png`，两张 JPG 会匹配，一张 JPG 加一张 PNG 不会。右侧「同扩展名多选」用两个 Rust 文件演示，可用「多项」对比混合扩展名。

在规则操作里选择「移到指定项前」或「移到指定项后」，填写同级目标在原始菜单中的标题。改名后仍按原始标题定位。目标缺失、重名、禁用或跨区时跳过移动。选「分隔线」可在命令前方、后方或两侧加线，菜单自动清理首尾和重复的线。

以下规则只在按住 Shift 右键单个文本文件时，把根菜单的「属性」移到「打开方式」之后。英文系统请将目标标题改成 `Open with`。

```toml
[[native_rules]]
id = "properties-after-open-with"
verb = "properties"
parent_path = []
condition = { targets = ["file"], selection = "single", extensions = ["txt"], where_expr = "key.shift" }
operation = { type = "place_after", title = "打开方式" }
```

### 给任务栏添加自定义命令

下面的项目只在任务栏显示。触发方式可在已有的 `[behavior]` 表中设置 `taskbar_menu = "right_click"`，另有 `"ctrl_right_click"` 和 `"off"` 可选。

```toml
[[items]]
id = "taskbar-display-settings"
title = "显示设置"
icon = "settings"
condition = { targets = ["taskbar"] }
action = { type = "open_url", url = "ms-settings:display" }
```

## 使用与排查

- **键盘操作**　↑ 和 ↓ 循环选择可用项，Home 和 End 跳到首尾，Page Up 和 Page Down 翻页。多栏中可用 ← 和 → 跨栏，→ 优先展开子菜单。Esc 逐级退出子菜单、清除搜索或关闭菜单。
- **应用命令**　终端和 VS Code 等预设依赖本机已安装的程序。「以 Notepad++ 编辑」优先使用原生命令。仅选中文件、根菜单中能唯一识别该灰显项且系统登记了有效的 Notepad++ 路径时，Arem 会直接启动编辑器并分别传入文件路径。
- **右键响应慢**　关闭真实菜单后，在 **系统集成 → 菜单响应时间** 刷新统计。最近 128 次有效样本只保存在内存里。采集时间包含图标处理，传输时间是估算值，显示时间截至窗口可见。第三方扩展同步初始化时仍可能产生等待。
- **兼容范围**　Arem 接入文件、文件夹、驱动器以及文件夹和桌面背景。任务栏空白处可单独启用。菜单规则受 Nilesoft Shell 启发，使用独立的 TOML 格式，无法直接导入 NSS 脚本。

## 开发与测试

| 模块 | 职责 |
| --- | --- |
| [arem-app](crates/arem-app) | 独立的 GPUI 进程，负责菜单渲染、Studio、托盘与预览 |
| [arem-core](crates/arem-core) | TOML 配置、条件判断、变量展开、菜单规则与命令执行计划 |
| [arem-hook](crates/arem-hook) | Explorer 内的 Rust Shell 扩展，获取选中项、读取原生菜单并校验原生命令 |
| [arem-win](crates/arem-win) | Windows 命名管道、注册表、图标、窗口定位和托盘接口 |

默认先读取根菜单，用户展开或搜索时再请求原生子菜单。旧版组件或依赖非常规原生命令的快捷栏会触发完整采集。GPUI 在独立进程中绘制窗口，原生命令由 Explorer 执行。

```powershell
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
```

在 x64 Windows 的 PowerShell 中运行 `./scripts/package-windows.ps1`，即可生成经过解压和校验的便携包与 SHA-256 文件，输出位于 `target/dist`。参见[便携版使用和升级](docs/PORTABLE.md)。

### 后台验证

日常回归可从 PowerShell 启动隐藏进程，原窗口会立即返回。下面两条查看日志的命令可以稍后执行。

```powershell
$run = ./scripts/test-background.ps1 -Detached
Get-Content -LiteralPath $run.Output -Tail 15
Get-Content -LiteralPath $run.Diagnostics -Tail 15
```

加入 `-Offline` 使用已缓存的依赖，加入 `-Package` 构建并校验便携包。省略 `-Detached` 时在当前终端等待结果。脚本检查格式、Clippy、工作区测试、计时工具、隐藏窗口和便携版更新回滚。成功时输出 `Arem background checks passed.`。图形测试需要可用的 Windows 图形设备。

测试不重启服务、不安装扩展，也不向桌面发送鼠标键盘事件。窗口创建时间与 Explorer 右键首帧是不同指标。真实焦点切换、重命名和第三方菜单交互需要单独验证。

有关验收范围和已知限制，参见[第六阶段记录](docs/phase-6-review.md)、[第五阶段交互与兼容性记录](docs/phase-5-review.md)、[第四阶段计划与验收](docs/phase-4-plan.md)及[第三阶段与 Nilesoft Shell 的对照](docs/phase-3-review.md)。

## 许可证

[MIT License](LICENSE) © 2026 xmtlzzz
