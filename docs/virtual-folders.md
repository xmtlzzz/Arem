# 虚拟文件夹和选区

“此电脑”和“回收站”可以没有磁盘路径。资源管理器把这样的选区或背景交给 Arem 时，可以按 Shell 身份筛选菜单。Studio 的回收站预览使用示例数据，不会读取或清空回收站。

## 配置示例

下面的命令只在回收站空白处显示。点击后复制固定标识 `recycle_bin`。

```toml
[[items]]
id = "copy-recycle-bin-id"
title = "复制虚拟位置标识"
condition = { targets = ["virtual"], where_expr = "sel.is_virtual_back && sel.virtual_id == 'recycle_bin'" }
action = { type = "copy_text", template = "@sel.virtual_id" }
```

在“此电脑”图标上右键时，可以用 `targets = ["virtual"]`、`selection = "single"` 和 `where_expr = "sel.virtual_id == 'this_pc'"`。如果还需要某条原生命令，追加 `&& menu.has_verb('manage')`。这个条件也能匹配灰显项，调用仍取决于原生命令是否可用。

| 条件或变量 | 含义 |
| --- | --- |
| `sel.is_virtual` | 本次为非文件系统选区或虚拟文件夹空白处 |
| `sel.is_virtual_back` | 仅虚拟文件夹空白处。普通目录空白处仍用 `sel.is_back` |
| `sel.virtual_id` | 单个项目或背景自身的标识。可取 `this_pc`、`recycle_bin`、`network`、`control_panel`、`other`。非虚拟场景中该值缺失 |
| `sel.count`、`sel.is_multi` | 选中项目数和多选状态。空白处计 0，多选的标识始终为 `other` |

单选时看选中项自身，不能用所在文件夹的标识代替。例如，选中回收站内一个项目，并不等同于选中回收站图标。上表前三个变量和 `sel.count` 支持直接加 `@` 用在模板中。

## 命令范围

- 自定义菜单项需要在自身或上级分组的 `condition.targets` 中明确包含 `"virtual"`。自定义快捷按钮需要在自身条件中指定。仅设置“全部”或只写表达式不会把旧的终端、编辑器等命令带到虚拟位置。
- 虚拟目标不提供 `@sel.path`、`@sel.paths` 或 `@sel.dir`，不会用 Shell 解析名代替路径。扩展名筛选不会匹配。新建、逐文件启动、复制路径、批量重命名、文件哈希等依赖文件系统的内置操作不可用。自定义脚本和普通启动项仍由配置作者决定参数，请避免依赖空路径。
- 原生菜单规则和原生快捷按钮继续匹配资源管理器实际提供的项目。Arem 保留原始命令 ID，不根据位置构造还原、清空等操作。参见[原生命令识别](native-identities.md)和[表达式](expressions.md)。

## 采集边界

默认沿用现有注册范围。注册新版 Hook 后，可在「系统集成」单独启用「虚拟文件夹」。确认后为当前用户增加 [Windows Folder 快捷菜单处理程序](https://learn.microsoft.com/en-us/windows/win32/shell/reg-shell-exts)，包括普通文件夹。停用该项会保留原有文件与目录处理程序。注销 Hook 时也会移除这项关联。若资源管理器未调用处理程序，Arem 无法接管该菜单。有效的 `CF_HDROP` 文件路径仍优先使用，桌面和普通目录背景保持原有行为。

缺少可用路径时，Arem 通过 `IShellItemArray` 检查选区，只接受全部成员都不带 `SFGAO_FILESYSTEM` 的非空数组。无法解析路径的背景还须带有 `SFGAO_FOLDER` 属性。属性读取失败、选区超限或该数组混有文件系统项目时，保留系统菜单。已知位置通过 Shell 的 PIDL 比较识别，不依赖本地化标题。无法归类的虚拟对象使用 `other`，传给应用的虚拟信息只有标识和数量。

自动测试使用 Windows 提供的“此电脑”和“回收站”PIDL 构造选区，检查单选、多选、背景和混合选区。菜单测试核对中英文预览、原生命令 ID 和快捷按钮。测试未激活 Explorer 钩子，也未执行原生命令，无法据此判断特定系统是否会把这些菜单交给已注册的处理程序。
