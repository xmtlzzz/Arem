# 配置与规则

Arem 的行为由一份 TOML 主配置和可选的模块文件描述。Studio 的 **保存配置** 会写入 `%APPDATA%\Arem\config.toml`；手动编辑前请先保存草稿，编辑完成后点 **重新加载配置**。配置可以启动外部程序或执行脚本，加载他人配置前请先检查内容和来源。

## 1. 菜单检查器与规则查找

在 **菜单检查器（Menu Inspector）** 点击 **读取下一次右键（Capture next menu）**，然后在 60 秒内对资源管理器里的文件、文件夹或空白处右键。展开要检查的子菜单，再按 `Esc` 关闭。检查器只采集一次，不会主动展开第三方菜单。

回到 Studio 后，可以按标题或命令筛选，点选条目查看原始路径、识别结果、命令键、分支作用域、命中顺序和磁盘探测回退；原生命令的识别规则见[原生命令识别](native-identities.md)。**查找解释（Rule lookup explanation）** 会逐条说明：

| 结果 | 含义 |
| --- | --- |
| **命中（Hit #n）** | 该规则在此条目上胜出，并按显示的顺序生效。 |
| **被覆盖（Shadowed by earlier Hide）** | 更早的隐藏规则先匹配，当前规则即使条件成立也不会显现。 |
| **未命中（Unmatched）** | 目标类型、选择数量、扩展名、Shift、`where`、父菜单路径或原生命令识别不匹配；界面会给出具体原因。 |

左侧保留原始菜单顺序，右侧是草稿预览。可以把条目拖到同一父菜单、同一区段的目标项之前；预览不会执行命令。直接隐藏、改名、换图标、分组、置顶或置底后保存即可应用。

**隐私说明**　快照包含所选路径和菜单内容，只保存在当前 Studio 窗口的内存中，清除快照或关闭窗口即释放。快照预览不能执行命令。保存规则时会写入所选标题、动词和父菜单匹配条件，标题可能含文件名等个人信息，分享配置前请检查。

### 精简与第三方命令收纳

在 **原生菜单规则** 中打开 **精简菜单**，可收起快捷栏已唯一绑定的根命令。禁用、同名冲突、改名或已分组的命令会保留，精简掉的条目仍可搜索。新预设默认启用，旧配置保留原有布局。

**收纳低频系统命令** 会添加六条可单独调整的根菜单分组规则。在 **原生菜单规则 → 常用规则** 点击 **按类别收纳第三方命令**，会在预览后把常见的压缩、编辑器、传输与云盘、安全、开发命令放入子菜单，每组可单独修改或关闭。

标题随文件名变化时，用 `find` 通配而不是固定标题，例如：

```toml
[[native_rules]]
id = "archive-third-party"
find = ['Compress to "*.zip"', '!*private*']
operation = { type = "move_to_submenu", submenu_title = "压缩" }
```

**系统集成** 还会报告 Arem 与 Nilesoft Shell 的重叠注册，只提示，不修改任何一方。详见[分组、通配符与扩展共存检查](phase-8-9-review.md)。

## 2. 右键应用管理

**右键应用管理（Menu apps）** 按文件与文件夹、桌面和空白处、新建菜单分类，搜索应用并关闭开关即可隐藏对应原生命令。它只控制 Arem 中的显示：

- **不写入 Windows 注册表**，不停用扩展，也不改动 `HKLM`；
- 设置保存在 `[behavior.hidden_menus]`；恢复时在 **已隐藏** 中重新打开开关并保存，下一次菜单即生效；
- 只读注册信息，不加载第三方 DLL、不执行命令；隐藏不会减少 Windows 已执行的扩展初始化；
- 与菜单检查器共用最近一次采集，重新读取会替换上一份快照；
- 按住 `Ctrl + Shift` 使用原生菜单时，Arem 的隐藏规则不生效。

完整范围、标记含义与限制见[右键应用管理](menu-apps.md)。

## 3. 快速模板

在 **自定义菜单 → 快速添加模板** 中按需添加并保存。旧配置不会自动插入新入口。

### 快速新建

点击 **快速新建**，预览会切到空白处。保存后在文件夹或桌面空白处右键，可按 `{date}`、`{time}`、`{guid}` 建文件夹，也可创建 TXT、Markdown、JSON、XML 和 HTML 文件。重名会自动编号，文件内容为字面 UTF-8 文本。进入子菜单可修改每项的名称模板和初始内容；预览不会写入磁盘。详见[快速新建](phase-10-create.md)。

### 复制工具

根据选区切换：多选时可按行复制路径、去重后的所在目录、文件 URI 或 Markdown 链接；空白处可复制当前目录和上级目录。

### 常用位置（Go To）

包含下载、最近使用的项目、回收站等 9 个位置和 4 个系统设置入口，可逐项编辑或删减。

### 动态目录

在后台读取本地固定磁盘，最多展开三级，每个目录最多显示 32 个子目录。首项打开所在目录，未展开的子目录可直接打开。点击 **刷新目录预览** 手动更新。

### 文件管理

改扩展名、批量添加前缀和反选。前两项会先列出改名清单，确认后才写入。反选要求资源管理器加载新版扩展并提供原始视图。参见[文件管理与回滚限制](file-tools.md)。

这些模板的实测与 Nilesoft 对照见[第十一至十三阶段记录](phase-11-13-review.md)；性能基准见 [bench.md](bench.md)，便携包升级与回退见 [PORTABLE.md](PORTABLE.md)。

## 4. 菜单场景

**自定义菜单 → 菜单场景** 可选择关闭、自动、开发、日常或极简。新配置和旧配置默认都关闭场景，切回关闭即可恢复原布局。

| 选项 | `menu_scene` | 效果 |
| --- | --- | --- |
| 关闭 | `"off"` | 按原有配置显示。 |
| 自动 | `"auto"` | 全部选中项都是识别出的开发文件时用开发场景，其余用日常场景。 |
| 开发 | `"development"` | 保留终端、代码工具和复制路径等入口，把其他项与共享、媒体、整理类原生命令收进「更多命令」。 |
| 日常 | `"daily"` | 把开发工具、预设系统子菜单和可识别的原生终端命令收进「更多命令」。 |
| 极简 | `"minimal"` | 只保留打开、剪切、复制、粘贴、重命名、删除、属性等常用操作。 |

自动模式只检查目标类型和文件扩展名，支持 `rs toml c h cpp hpp cs go java kt swift py rb php js jsx ts tsx vue html css sql sh ps1 bat cmd` 等；目录、空白处、混选普通文件或未知类型使用日常场景，不扫描工程目录。按住 `Shift` 右键可临时查看完整 Arem 菜单，原生绕过键优先。场景不会安装工具，也不会修改目标路径或命令参数。详见[菜单场景](scenes.md)。

## 5. 规则检查与恢复

**原生菜单规则 → 智能规则检查** 查找重复、冲突、被覆盖的规则和明确缺失的本地程序。先在菜单检查器采集一次，还能看到本次未匹配的规则和疑似残留项。

**系统集成** 支持撤销、重做、对比、恢复和导出配置，并按阶段列出菜单响应时间的中位数与 P95。连续三次弹窗显示失败时，文件右键会暂时放行给 Windows，**30 秒后自动允许重试**。常驻进程的空闲交接也会在存在未保存草稿或执行中的文件任务时推迟。详见[第十五至十七阶段说明与验证](phase-15-17-review.md)。

## 6. 条件规则、表达式与只读文件探测

自定义项和原生规则共享目标类型、选择数量、扩展名、Shift 和 `where` 表达式过滤，条件共同生效。

| 字段 | 说明 |
| --- | --- |
| `targets` | `file`、`directory`、`background`、`desktop`、`drive`、`multiple`、`taskbar`、`virtual`、`any`。 |
| `selection` | `single`、`multiple`、`same_extension`、`any`。`same_extension` 要求两个及以上文件，且每个路径都有相同的非空后缀。 |
| `extensions` | 扩展名列表，忽略前导点和大小写；`same_extension` 时要求每一项都符合。 |
| `where_expr` | 返回布尔值的表达式；`key.shift` 表示本次右键按住了 Shift。 |

Studio 的「同扩展名多选」用两个 Rust 文件演示；切到「多项」可比较混合扩展名，确认 `same_extension` 不会把一张 JPG 加一张 PNG 视为同组。扩展名填 `jpg, png` 时，两张 JPG 会匹配，一张 JPG 加一张 PNG 不会。

**相对定位**　`operation = { type = "place_after", title = "打开方式" }` 或 `place_before` 会把命令放到同级、唯一且启用的目标项前/后。始终填写**原始标题**，改名后仍按原始标题定位；目标缺失、重名、禁用或跨区时跳过移动。

**分隔线**　`operation = { type = "add_separator", position = "before" | "after" | "both" }`。菜单会自动清理首尾和重复的分隔线。

**表达式**　条件可引用文件大小、属性和时间。例如 `has_ext('txt') && defined(sel.size) && sel.size < 1024` 只匹配首项为小于 1 KiB 的 TXT：

```toml
[[items]]
id = "small-txt"
title = "小于 1 KiB 的文本"
condition = { targets = ["file"], selection = "single", where_expr = "has_ext('txt') && defined(sel.size) && sel.size < 1024" }
action = { type = "copy_text", template = "@sel.name | @sel.size B" }
```

用 `@expr(if(sel.readonly, '只读', '普通'))` 插入条件文本。完整函数、缺失值语义和模板展开规则见[表达式与缺失值](expressions.md)。

**只读文件探测**　文件查询只接受本地固定盘的普通绝对盘符路径，最多 4096 个 UTF-8 字节、64 级父目录；跳过 UNC、设备路径、映射网络盘、可移动盘、备用数据流和带重解析点的父目录。查询选中项自身的元数据，不跟随最终符号链接、不读文件内容、不访问媒体标签或 Shell 扩展属性。因此**不可达的 UNC 路径不会触发 SMB 超时阻塞**。扩展探测默认开启；需要彻底关闭时，在 `[behavior] file_predicates = false`，所有文件/目录探测立即短路为零磁盘 I/O，纯属性判断如 `sel.is_file` 仍可用。

**UNC 与根路径**　`sel.is_unc` 表示所有选中路径均为 UNC，`sel.has_unc` 表示至少一项为 UNC；右键空白处时检查当前目录。`@sel.root` 取首项或当前目录的盘符根、共享根；映射盘按盘符处理。

**脚本命令**　`shell_command` 会注入 `AREM_SEL_*` 环境变量，并提供 PowerShell 的 `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` 与 cmd.exe 的 `@sel.path_cmd` / `@sel.dir_cmd` 安全引用模板；详见第 9 节「`shell_command`：安全模板与 `AREM_SEL_*` 环境变量」。

## 7. 分文件模块导入

把可信的 TOML 文件放进 `%APPDATA%\Arem\imports`，再在主配置中引用：

```toml
[[imports]]
file = "batch-copy.toml"
enabled = true
```

在 **系统集成 → 菜单模块** 点击 **创建批量复制示例**，Studio 会创建 [batch-copy.toml](../examples/batch-copy.toml) 并把引用加入草稿。切换到「多项」预览，展开「批量复制」，确认后保存；单选时这组命令自动隐藏。模块支持 `[[items]]` 及其子项和 `[[native_rules]]`，按声明顺序追加到主配置之后，不允许递归导入。

示例可复制名称、主体、完整路径或正斜杠路径，每行一项；模块内的标签为中文，可直接在文件里修改。

文件已存在时，也可以直接在 Studio 输入文件名并点击 **添加模块**。

外部修改模块后先点 **刷新模块** 核对草稿。导入前会显示冲突预览，冲突项自动跳过，并支持**一键撤销**本次导入。保存和导出主配置时只保留引用，迁移时请一起复制 `imports` 目录。模块可包含外部命令，**只加载可信文件**。示例、限制与检查命令见[菜单模块](phase-7-modules.md)。

### 从 Nilesoft Shell `.nss` 迁移（尽力而为）

**系统集成 → 导入** 面板提供 **从 .nss 转换 / Convert .nss** 按钮：把 Nilesoft Shell `.nss` 文本粘贴到导入文本框后点击，转换结果会替换文本框并进入片段导入预览；可转换自定义菜单项与部分原生规则，冲突项仍自动跳过，应用后支持**一键撤销**上次导入。转换只做文本映射，不执行 `.nss` 中的命令，也不改动磁盘上的配置或 Nilesoft 安装。无法完整映射的属性、条件、模板或图标会以**结构化警告**列出（行号、警告代码与说明；界面列出前三条并提示剩余数量），请逐条核对后再保存。

也可以使用离线 CLI，不启动 Studio 或常驻进程：

```powershell
.\arem-app.exe --convert-nss .\shell.nss > converted.toml
```

标准输出为转换后的 TOML 片段，标准错误输出条目计数摘要与全部警告；退出码 `0` 表示成功、`1` 表示读取/解析/转换失败、`2` 表示参数错误或输入超过 256 KiB 上限。输入必须是 UTF-8 普通文件；嵌套深度上限 8，单次最多转换 256 条规则。转换前的语法错误会直接报错，被忽略的构造只产生警告。迁移是**尽力而为**，不保证覆盖全部 Nilesoft 语法或行为等价；把外部命令或脚本写入配置前请先人工审查。

## 8. 外观与交互

在 **外观与主题** 中调整，保存后在真实菜单和预览中生效：

- **主题**　深色 Fluent、浅色 Fluent、Nilesoft Dark、Midnight Glass 和自定义配色；背景支持 Acrylic、Mica、纯色和透明。
- **图标包**　把可信的本地图标包放进 `%APPDATA%\Arem\icons\<包名>`，在 Studio 填入包名；支持 `auto` / `light` / `dark` 变体，默认 16 px，实际限制在 12–20 px。本地图标包在 Studio（GPUI）与 Win32 原生渲染器（`arem-runtime.exe`，零图形 DLL）中均原生可用，不触发 `--compat-server` 回退。图标缺失、解码失败或文件失效时自动回退原图或默认图标，不影响菜单打开。约定见[本地图标包](icon-packs.md)。
- **密度**　紧凑（Compact）、标准（Standard）、宽松（Comfortable）三档，调整行高与默认行距；行距可再单独设为 0–8 px。
- **子菜单延时**　鼠标悬停展开延时，键盘方向键始终立即展开。
- **高对比度**　Win32 原生渲染路径在系统高对比度模式下强制行高 ≥ 28 px、行距 ≥ 2 px、2 px 边框，紧凑密度和 0 行距也不能压缩可读性。
- **不透明度与字体**　可预览透明度和字号；透明/Acrylic/Mica 主题与不透明度低于 1 由 Win32 原生渲染器直接绘制（预乘 Alpha 表面合成），仅屏幕阅读器激活时回退 GPUI。

Win32 渲染器在 `native_renderer = "enabled"` 下原生覆盖本地文件、常规文件夹、驱动器、空白处/桌面、多选、虚拟文件夹、经词法校验的 UNC 路径、本地图标包与透明/Acrylic/Mica 背景，仅当前屏幕阅读器激活（`SPI_GETSCREENREADER`）时在展示前回退 `arem-app.exe --compat-server`；`trial_local_files` 仍是历史窄档位，只覆盖本地单 `.txt`、本地单文件夹与任务栏，其余场景按需回退。设备路径、相对路径或格式错误的路径等不合法场景也保留 GPUI 回退。

### 文件菜单加速

Studio 的 **系统集成 → 文件菜单加速**、Studio 搜索（「文件菜单加速」「:multi」「:folders」「:slow」等）与 `[behavior] custom_first_extensions` 使用同一组内置 token：`:documents`、`:images`、`:archives`、`:folders`、`:multi`、`:slow`。`:multi` 默认关闭，显式启用后仅对 2–64 个经核实的同一父目录本地固定磁盘常规文件/文件夹显示自定义首屏，跳过 UNC、重解析点、快捷方式、空白与不匹配命中；`:slow` 只学习单个文件扩展名，永不学习多选。完整安全规则与回退见[文件菜单模式](file-menu-modes.md)。

## 9. 完整 TOML 示例

把示例合并到现有配置时，确保每条规则的 `id` 唯一。若配置里已有 `items = []` 或 `native_rules = []`，先移除对应的空数组声明。

### 复制不含扩展名的文件名

只在单选文件时显示。右键 `report.pdf` 并点击，剪贴板得到 `report`。

```toml
[[items]]
id = "copy-file-stem"
title = "复制文件名（不含扩展名）"
position = "top"
condition = { targets = ["file"], selection = "single" }
action = { type = "copy_text", template = "@sel.stem" }
```

### 只隐藏指定子菜单内的命令

只隐藏「打开方式」中的 Visual Studio Code，其他位置的同名命令保留。`parent_path` 从外到内填写原始菜单标题或 `verb:名称`；省略匹配所有层级，`[]` 仅匹配根菜单。Studio 中对应留空或单独填写 `/`。

```toml
[[native_rules]]
id = "hide-vscode-under-open-with"
title = "Visual Studio Code"
parent_path = ["verb:openwith"]
operation = { type = "hide" }
```

### 按 Shift 调整根菜单顺序

只在按住 Shift 右键单个文本文件时，把根菜单的「属性」移到「打开方式」之后。英文系统请把目标标题改成 `Open with`。

```toml
[[native_rules]]
id = "properties-after-open-with"
verb = "properties"
parent_path = []
condition = { targets = ["file"], selection = "single", extensions = ["txt"], where_expr = "key.shift" }
operation = { type = "place_after", title = "打开方式" }
```

### 给任务栏添加自定义命令

只在任务栏显示；触发方式由 `[behavior] taskbar_menu` 决定。

```toml
[[items]]
id = "taskbar-display-settings"
title = "显示设置"
icon = "settings"
condition = { targets = ["taskbar"] }
action = { type = "open_url", url = "ms-settings:display" }
```

### 变量与排除项

`@sel.path`、`@sel.paths`、`@sel.dir`、`@sel.count` 分别代表第一个选中路径、全部选中路径（Windows 引号参数列表）、当前目录和选择数量；`@sel.name`、`@sel.stem`、`@sel.ext` 等可用于标题和复制模板。需要把路径安全地拼进脚本命令时，请使用下面的 `@sel.path_ps` / `@sel.dir_ps` / `@sel.paths_ps` 或 `@sel.path_cmd` / `@sel.dir_cmd`。更多内置写法见[预设规则](../crates/arem-core/src/presets.rs)。

需要排除特定窗口时，在 **系统集成** 填写进程文件名或顶层窗口类名，每行一项（对应 `[behavior] excluded_processes` / `excluded_window_classes`）。当前宿主只有 `explorer.exe`，排除它会放行所有菜单。

### `shell_command`：安全模板与 `AREM_SEL_*` 环境变量

`action = { type = "shell_command", ... }` 会先展开 `script` 中的 `@sel.*` 模板，再把以下环境变量注入子进程：

| 环境变量 | 内容 |
| --- | --- |
| `AREM_SEL_PATH` | 首个选中项的完整路径（无选中项时为空） |
| `AREM_SEL_DIR` | 当前目录（文件所在目录；空白处为当前目录） |
| `AREM_SEL_NAME` | 首个选中项的文件名（含扩展名） |
| `AREM_SEL_STEM` | 首个选中项的文件名（不含扩展名） |
| `AREM_SEL_EXT` | 首个选中项的扩展名（不含前导点） |
| `AREM_SEL_COUNT` | 选中项数量 |
| `AREM_SEL_PATHS` | 全部选中路径，每行一个（换行分隔）；**仅在多选（选中项多于 1 个）时注入**，单选时该变量不存在 |

- **只注入 `shell_command`**：`launch` 不注入 `AREM_SEL_*` 环境变量（`launch` 的 `program` / `args` / `working_dir` 仍会展开 `@sel.*` 模板，但子进程环境中没有这些变量）。多选脚本应使用 `@sel.paths_ps`，或先确认 `AREM_SEL_PATHS` 是否存在。
- 环境变量保留原始路径字符串，不负责命令行引用；把不可信文件名拼进脚本时，请使用下表中的安全引用模板：

| 模板 | 含义 |
| --- | --- |
| `@sel.path_ps` | 首个选中路径，PowerShell 单引号字面量（内部单引号自动双写） |
| `@sel.dir_ps` | 当前目录，PowerShell 单引号字面量 |
| `@sel.paths_ps` | 全部选中路径，空格分隔的 PowerShell 单引号字面量列表 |
| `@sel.path_cmd` | 首个选中路径，cmd.exe 安全引用（处理引号、`%`、`!` 与控制字符） |
| `@sel.dir_cmd` | 当前目录，cmd.exe 安全引用 |

**不存在 `@sel.paths_cmd`**：Arem 没有为多选路径提供 cmd.exe 模板，请勿在配置或文档中自行拼造。多选请改用 PowerShell 的 `@sel.paths_ps`，或在脚本中读取 `AREM_SEL_PATHS` 逐行处理。

PowerShell 示例（单选）：

```toml
[[items]]
id = "show-in-powershell"
title = "在 PowerShell 中显示选中文件"
condition = { targets = ["file"], selection = "single" }
action = { type = "shell_command", shell = "powershell", script = "Get-Item -LiteralPath @sel.path_ps | Select-Object FullName, Length" }
```

cmd.exe 示例（单选）：

```toml
[[items]]
id = "open-dir-in-cmd"
title = "在 cmd 中查看所在目录"
condition = { targets = ["file"], selection = "single" }
action = { type = "shell_command", shell = "cmd", script = "cd /d @sel.dir_cmd && dir @sel.path_cmd" }
```

PowerShell 多选示例：

```toml
[[items]]
id = "list-selected-paths"
title = "列出所有选中路径"
condition = { targets = ["file"], selection = "multiple" }
action = { type = "shell_command", shell = "powershell", script = "Write-Output @sel.paths_ps; Write-Host ('共 ' + $env:AREM_SEL_COUNT + ' 项')" }
```

## 10. 键盘操作与排查

- **键盘**　`↑` / `↓` 循环选择，`Home` / `End` 跳到首尾，`Page Up` / `Page Down` 翻页。多栏中 `←` / `→` 跨栏，`→` 优先展开子菜单。`Esc` 逐级退出子菜单、清除搜索或关闭菜单。
- **搜索**　直接键入文字即可筛选子菜单中的命令；快捷栏提供剪切、复制、粘贴、重命名、删除和属性。
- **长菜单**　按工作区自动选择最少栏数并优先完整展开；仍超高时隐藏滚动条，支持滚轮、上下边缘悬停和键盘翻页。
- **应用命令**　终端和 VS Code 等预设依赖本机已安装的程序。「以 Notepad++ 编辑」优先使用原生命令；仅选中文件、根菜单中能唯一识别该灰显项且系统登记了有效 Notepad++ 路径时，Arem 会直接启动编辑器并分别传入文件路径，不强行放行禁用项。
- **右键响应慢**　关闭真实菜单后，在 **系统集成 → 菜单响应时间** 刷新统计；也可运行 `arem-app.exe --menu-timings | Out-String`，读取最近一次分段耗时和最近 128 次有效样本的中位数 / P95。统计只保存在内存，采集包含图标处理，传输时间是估算值，显示时间截至窗口可见；第三方扩展同步初始化仍可能产生等待。详见[第十八阶段记录](phase-18-review.md)。
- **兼容范围**　Arem 接入文件、文件夹、驱动器，以及文件夹背景和桌面背景；任务栏空白处可单独启用。虚拟目录默认关闭，需在注册当前版本 Hook 后单独启用。菜单规则受 Nilesoft Shell 启发，但使用独立 TOML 格式；可通过 **系统集成 → 导入 → 从 .nss 转换 / Convert .nss** 或 `arem-app.exe --convert-nss <file.nss>` 做**尽力而为**的迁移（结构化警告、冲突跳过、一键撤销），结果需人工核对，不能保证覆盖全部 Nilesoft 语法。系统集成会提示与 Nilesoft Shell 的重叠注册，但不会修改任何一方。`native_renderer = "enabled"` 仅在屏幕阅读器激活时回退 GPUI；`trial_local_files` 仍只覆盖本地单 `.txt`、本地单文件夹与任务栏。
- **配置检查**　`arem-app.exe --check-config <config.toml>` 只解析主配置和已启用模块，退出码 `0` / `1` / `2` 分别表示成功、读取失败、参数错误；不执行命令，也不验证程序是否安装。
