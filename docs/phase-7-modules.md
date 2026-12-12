# 第七阶段 · 菜单模块与批量复制

[第六阶段](phase-6-review.md)可以直接从真实菜单编辑规则。这一阶段把可分享的规则放到独立文件，便于分别维护开发、压缩、文件管理和任务栏工具。

## 第一次使用

1. 在「系统集成 → 菜单模块」点「创建批量复制示例」。这会立即创建 `%APPDATA%\Arem\imports\batch-copy.toml`，将引用加入草稿。已有同名文件会保留，可输入文件名再点「添加模块」。
2. 选择「多项」预览，展开「批量复制（2 项）」。切到「文件」预览，确认单选时子菜单消失。
3. 保存配置，再右键两个文件。选「复制文件名（不含扩展名）」时，`report.v2.pdf` 和 `记录.txt` 会得到两行文本，分别是 `report.v2` 和 `记录`。
4. 改动模块后，在 Studio 点击「刷新模块」检查草稿。保存后常驻进程才使用这份草稿。直接「重新加载配置」会重新读取并应用磁盘上的主配置和模块，已有未保存草稿会保留。

## 模块内容

参见[完整示例](../examples/batch-copy.toml)。模块支持自定义项 `[[items]]`、子项和原生规则 `[[native_rules]]`。主题、快捷栏和行为设置放在主文件。例如在 `imports\text-tools.toml` 写入以下规则，仅在单选文本文件时将「打开方式」置顶。

```toml
[[native_rules]]
id = "text-tools.open-with"
verb = "openwith"
parent_path = []
condition = { targets = ["file"], selection = "single", extensions = ["txt"] }
operation = { type = "promote_to_top" }
```

在 Studio 输入 `text-tools.toml` 并添加，或在主配置 `config.toml` 添加下面的引用。

```toml
[[imports]]
file = "text-tools.toml"
enabled = true
```

- 主配置的规则先应用，模块按引用顺序追加。菜单检查器会标出命中模块的文件名及规则 ID。修改模块内规则请编辑源文件。
- 停用后跳过文件读取，移除引用保留文件。导出 TOML 不包含模块内容。复制或备份时保留主配置和同级的 `imports` 文件夹。
- 每份主配置最多引用 32 个文件，每个最多 256 KiB。只接受 `imports` 直属的 TOML 文件，拒绝路径、目录链接和文件链接。模块不嵌套。请先检查外部模块中的命令、参数和脚本。
- 同一类条目的 ID 应唯一，包括嵌套子项。启用模块文件缺失、与现有 ID 冲突或解析失败时，重新加载不会替换已生效的配置。启动读取失败时，请修复文件再重新加载，避免把临时预设保存到原文件上。
- 渲染菜单时使用内存中的模块，右键不会读取模块文件。保存前会重新检查内容。磁盘上启用的模块发生变更时，需要先刷新确认。

## 批量复制变量

| 模板 | 每行内容 |
| --- | --- |
| `@sel.paths_lines` | 完整路径 |
| `@sel.names_lines` | 文件名，含扩展名 |
| `@sel.stems_lines` | 文件名，去掉最后一个扩展名 |
| `@sel.posix_lines` | 使用正斜杠的路径 |

所有结果沿用 Explorer 提供的顺序。变量只展开一次。请在「复制文本」动作中使用。启动程序时如果需要多个独立参数，仍使用单独的 `@sel.paths` 参数。

## 离线检查

在解压目录运行下面的 PowerShell 命令。检查进程不会打开 Studio、连接常驻实例、执行菜单命令或修改用户配置。

```powershell
$config = Join-Path $env:APPDATA 'Arem\config.toml'
$proc = Start-Process -FilePath '.\arem-app.exe' -ArgumentList @('--check-config', ('"' + $config + '"')) -WindowStyle Hidden -Wait -PassThru
$proc.ExitCode
```

返回 0 表示主文件和启用的模块可加载。返回 1 表示文件读取或解析失败，返回 2 表示参数有误。文件检查不判断外部程序是否安装，也不保证任意脚本安全。

## 参考与范围

分文件组织的设计参考了 [Nilesoft Shell 的 Import](https://nilesoft.org/docs/configuration)，批量文本处理参考了 [Shell 的多选取值方式](https://nilesoft.org/docs/functions/sel)。Arem 使用自己的 Rust 实现和 TOML 配置。尚不支持 NSS 解释器、同一模块嵌入多个菜单位置或按文件系统目录动态枚举子菜单。
