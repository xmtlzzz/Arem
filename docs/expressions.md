# 菜单条件与模板表达式

在 Studio 的筛选表达式中直接写返回布尔值的条件。TOML 对应 `condition.where_expr`。标题、复制文本和命令参数可使用 `@sel.size` 等变量，或用 `@expr(...)` 插入表达式结果。表达式内部变量不带 `@`。

下面的菜单项只在选中一个最近 24 小时内修改的本地 TXT 文件时显示。点击后复制文件名、字节数和本地修改时间。

```toml
[[items]]
id = "recent-txt"
title = "复制文件信息 · @expr(if(sel.readonly, '只读', '普通'))"
condition = { targets = ["file"], selection = "single", where_expr = "has_ext('txt') && defined(sel.size) && age_seconds(sel.modified) >= 0 && age_seconds(sel.modified) < 86400" }
action = { type = "copy_text", template = "@sel.name | @sel.size B | @expr(local_time(sel.modified))" }
```

## 选区、文件属性和时间

多选时以下文件属性只看第一项。点击目录空白处时没有选中项，可用 `sel.dir` 取得背景目录。需要限制多选时请设置 `selection = "single"`。

| 变量 | 结果 |
| --- | --- |
| `sel.name`、`sel.stem`、`sel.ext` | 文件名、去掉末段扩展名的文件名、末段扩展名 |
| `sel.path`、`sel.parent`、`sel.root`、`sel.dir` | 完整路径、父目录、盘符或共享根、当前目录 |
| `sel.count`、`sel.is_file`、`sel.is_dir`、`sel.is_multi` | 数量及选区类型判断 |
| `sel.is_virtual`、`sel.is_virtual_back`、`sel.virtual_id` | [虚拟选区、空白处和位置标识](virtual-folders.md)。例如 `sel.is_virtual_back && sel.virtual_id == 'recycle_bin'` |
| `sel.is_unc`、`sel.has_unc` | 全部或任一选中项为 UNC 路径。空白处检查背景目录 |
| `sel.has_view` | 捕获信息中有资源管理器视图句柄。不能据此保证窗口仍然存在 |
| `key.shift`、`key.ctrl`、`key.alt`、`key.win` | 捕获时的修饰键 |
| `sel.exists` | 本次能否取得元数据。返回 false 也可能是路径受限、无访问权限或超时 |
| `sel.size` | 文件字节数，目录缺失 |
| `sel.attributes` | Windows 原始属性位掩码，十进制整数 |
| `sel.readonly`、`sel.hidden`、`sel.system`、`sel.archive`、`sel.reparse` | 只读、隐藏、系统、存档、重解析点标志。只读标志不能判断实际写入权限 |
| `sel.created`、`sel.modified`、`sel.accessed` | 创建、最后修改、最后访问时间，均为 Unix 秒 |
| `time.now` | 本次求值的当前 Unix 秒 |
| `process.name`、`window.class` | 采集来源的进程文件名、顶层窗口类。未采集时缺失。可在模板直接加 `@` |
| `sys.os`、`sys.arch`、`sys.is_64bit` | Arem 的编译目标系统、架构及是否为 64 位程序，例如 `windows`、`x86_64`、`true`。可直接加 `@` |

新增文件属性和时间都支持直接加 `@` 插入模板。其他条件变量可写为 `@expr(key.shift)` 等。模板只展开一遍，返回值中的 `@sel.name` 等字符会原样保留。无法解析的模板表达式保留原文，错误的筛选条件不匹配。

## 函数

| 示例 | 效果 |
| --- | --- |
| `if(key.shift, sel.path, sel.name)` | 按条件二选一，两个分支必须同类型 |
| `defined(sel.size)` | 判断值是否可用，0 和空字符串也算有值 |
| `coalesce(sel.size, -1)` | 缺失时使用同类型的备用值 |
| `has_ext('.TXT')` | 首项扩展名匹配，忽略大小写和前导点。原有 `sel.has_ext` 表示任一选中项有扩展名 |
| `lower(sel.ext)`、`upper(sel.stem)` | 转小写、转大写 |
| `contains(sel.name, '报告')`、`starts_with(sel.name, 'A')`、`ends_with(sel.name, '.zip')` | 区分大小写，也支持 `sel.name contains '报告'` 这样的中缀写法 |
| `age_seconds(sel.modified)` | 当前时间减去给定时间，未来的时间返回负数 |
| `local_time(sel.modified)` | Windows 本地时间，格式为 `2026-01-02 15:04:05` |
| `process.is('explorer.exe')`、`window.is('CabinetWClass')` | 对采集值做 ASCII 大小写无关的精确比较。不会枚举进程或查询前台窗口 |
| `menu.has_verb('emptyrecyclebin')` | 本次原始根菜单是否含指定命令键，包括灰显项。不会展开子菜单。可用于收窄虚拟菜单规则，不能用于确认扩展来源 |
| `sel.item(1)` | 从 0 开始的第二个选中路径。下标越界时缺失 |
| `path.name(sel.item(1))`、`path.stem(sel.path)`、`path.ext(sel.path)` | 取文件名、主体、扩展名。扩展名不含前导点 |
| `path.parent(sel.path)`、`path.root(sel.dir)` | 取父目录或盘符、共享根。无法取得时缺失 |
| `path.is_absolute(sel.path)`、`path.is_unc(sel.dir)` | 检查完整盘符或共享路径、UNC 路径 |
| `path.join(sel.dir, 'build/out.txt')` | 给绝对路径追加相对路径。子路径含空段、`.`、`..`、冒号或空字符时缺失。只拼接文字，不验证文件是否存在或是否可安全访问 |
| `path.uri(sel.path)`、`path.posix(sel.path)` | 生成绝对路径的文件 URI，或仅把反斜杠替换为正斜杠 |
| `trim(sel.stem)` | 去掉两端空白 |
| `regex.match(sel.name, '(?i)^report-[0-9]+[.]pdf$')` | 判断是否含有匹配片段。用 `^` 和 `$` 限定全名，`(?i)` 忽略大小写 |
| `regex.find(sel.name, '[0-9]+')` | 首个匹配片段，找不到时缺失。可用 `coalesce` 指定备用值 |

正则第二参数必须是字符串字面量。按 Rust regex 语法解析，启用 Unicode 大小写及 Perl 字符类，不支持环视与反向引用。模式最多 512 个 UTF-8 字节，编译规模上限 128 KiB，嵌套上限 32。无效或超限模式会提示表达式错误。每个求值线程缓存最近插入的 16 个编译结果，不缓存选中路径。输入超过 16 KiB 时按缺失处理。

优先级从高到低为 `!`、比较、`&&`、`||`。支持括号和最多 64 层嵌套。比较双方类型必须相同。字符串用单引号或双引号，表达式里的反斜杠写成 `\\`。未选中的分支仍会检查语法和类型。

## 缺失值和响应时间

- 无法取得的属性在模板中输出空串。涉及缺失值的比较和取反仍然缺失，最终作为条件时不匹配，因此 `!sel.readonly` 和 `sel.size != 0` 都不会误选不可读取的文件。可用 `defined` 或 `coalesce` 显式处理。逻辑运算中，确定为真的任一项足以让 `||` 成立，确定为假的任一项足以让 `&&` 不成立。
- 仅使用名称、路径、修饰键或时间不会读取磁盘。短路跳过的分支不会请求文件信息。一次菜单解析共用一份元数据，包括读取失败的结果。执行命令时重新求值。
- 文件查询只接受本地固定盘的普通绝对盘符路径，最多 4096 个 UTF-8 字节、64 级父目录。跳过 UNC、设备路径、映射网络盘、可移动盘、备用数据流及带重解析点的父目录。查询选中项自身的元数据，不跟随最终符号链接，不读取文件内容、媒体标签或 Shell 扩展属性。
- 查询在单独线程执行，每个进程最多同时进行 4 次。等结果最多 16 毫秒，超时后按缺失处理，后台查询可能稍后才结束。此预算不包括线程启动、菜单采集或绘制。
