# 原生命令识别与检查器

打开「菜单检查器」，开始采集，在资源管理器里打开菜单并展开需要查看的子菜单。关闭菜单后，选中一项即可查看原始标题、命令键、当前层能否唯一匹配及已命中的规则。未加载的子菜单没有可供检查的子项。

检查器优先用本层唯一的命令键描述父菜单，例如 `verb:sendto`。遇到同层重复的命令键时，改用原始显示标题。重复标题或父路径不明确时不生成规则。Windows 菜单的命令键来自完整标题及本地化别名，无法据此确认扩展发布者。已有显式动词优先。匹配不会生成执行 ID，也不会改变命令启用状态。

以下规则仅隐藏「发送到」中的压缩文件夹，保留「新建」下的同名项。

```toml
[[native_rules]]
id = "hide-sendto-zip"
enabled = true
parent_path = ["verb:sendto"]
verb = "sendto.zip"
operation = { type = "hide" }
```

| 原始父菜单键 | 仅在此菜单下推断的键 |
| --- | --- |
| `new` | `new.folder`、`new.shortcut`、`new.text`、`new.zip` |
| `sendto` | `sendto.zip`、`sendto.desktop`、`sendto.mail` |
| `eye`（查看） | `view.extra_large`、`view.large`、`view.medium`、`view.small`、`view.details`、`view.list`、`view.tiles`、`view.content` |
| `sortby` | `sort.name`、`sort.modified`、`sort.size`、`sort.type`、`sort.asc`、`sort.desc` |

这些键用于显示规则，快捷栏不会通过「名称」「文件夹」等通用词猜测执行目标。其他类别还包括 `scanwithdefender`、`openwithpowershell`、`versionhistory`、`unlockdrive`、`recyclebinproperties`、`systemproperties` 等。详见[中英文标题表](../crates/arem-core/src/context/commands.rs)。

已有采集可通过 [`menu.has_verb('emptyrecyclebin')`](expressions.md) 等条件识别根命令。需要区分“选中回收站”和“回收站空白处”时，可结合[虚拟文件夹标识和选区](virtual-folders.md)。纯虚拟位置能否采集仍取决于 Shell 是否调用已注册的处理程序。

「原生菜单规则 → 常用规则」里的第三方分组仅匹配根菜单，增加了 NanaZip、PeaZip、更多编辑器、云盘、安全和开发工具的中英文标签。已添加的分组保留原有匹配列表，升级不会覆盖手动修改。
