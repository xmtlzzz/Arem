# Arem · Windows 11 x64 便携版

## 先预览，再接管

1. 解压到固定目录，例如 `D:\Apps\Arem`。保持 `arem-app.exe` 和 `arem_hook.dll` 同目录。可以用 PowerShell 的 `Get-FileHash` 和 `SHA256SUMS.txt` 核对文件。
2. 双击 `arem-app.exe` 打开 Studio。首次打开可以直接预览菜单。配置保存在 `%APPDATA%\Arem\config.toml`，同一用户的不同副本共用这份配置和常驻实例。
3. 在「系统集成」检查 DLL 和命名管道，按需启用经典菜单、注册 Hook 并启用 Arem。注册仅针对当前用户。先完成文件操作，再点击「重启资源管理器」。任务栏会短暂消失，文件夹窗口可能关闭。
4. 在「原生菜单规则」选择是否精简重复命令。旧配置保留原有布局。任务栏空白处菜单需要在「系统集成」单独启用。按住 Ctrl + Shift 再右键可临时使用原菜单。
5. 若要编辑真实菜单，在「菜单检查器」点击「读取下一次右键」。60 秒内对文件或文件夹右键，展开目标子菜单，按 Esc 关闭。返回 Studio 选择项目并编辑，检查右侧预览，保存后生效。快照仅保存在当前窗口，清除或关闭窗口后释放。

## 快速新建

在「自定义菜单 → 快速添加模板」点击「快速新建」并保存。右键文件夹或桌面空白处即可创建文件和文件夹。名称支持 `{date}`、`{time}` 和 `{guid}`，重名自动编号。预览新建命令不会写入磁盘。若要退回不支持新建动作的旧版本，先删除相应规则并保存，或还原升级前备份的配置。

## 菜单模块

在「系统集成 → 菜单模块」创建批量复制示例，在「多项」预览检查后保存。示例写入 `%APPDATA%\Arem\imports\batch-copy.toml`，不会覆盖同名文件。主配置只保存引用，备份时请同时复制 `imports` 目录。模块可包含外部命令，只加载可信文件。使用 `arem-app.exe --check-config <config.toml>` 可单独检查配置和启用的模块，退出码 0 表示读取成功。

## 升级、回退和卸载

- 更新前先保存 Studio 草稿，备份配置和完整旧目录。只运行可信来源的命令或配置，规则可以启动程序和脚本。
- 变更目录或替换已加载的 DLL 前，先在旧版「系统集成」注销 Hook，保存文件操作后重启资源管理器，再从托盘退出。更新时应同时替换 EXE 和 DLL，重新注册并重启资源管理器。回退时按相同步骤恢复旧版文件和对应配置。
- 卸载时先注销 Hook、重启资源管理器并退出托盘，再移除程序目录。个人配置可以保留。如使用其他菜单扩展，请同时核对经典菜单设置。

## Quick start

**System Integration → Menu modules** can create a batch copy example. Check the multiple selection preview, then save to apply. Include the neighboring `imports` folder when backing up or moving your settings.

Extract the complete archive to a permanent folder on Windows 11 x64. Open `arem-app.exe` for a preview. In System Integration, enable classic menus if needed, register the Hook, enable Arem and restart Explorer after finishing file operations. Hold Ctrl + Shift while right-clicking to bypass Arem.

Menu Inspector captures one Explorer menu for a read-only preview. Expand any submenus you need and dismiss the menu. Edit the resulting rules and save to apply. New configurations hide duplicates of available quick actions. Existing settings keep their layout.

Save your draft and back up the folder and `%APPDATA%\Arem\config.toml` before an upgrade. Unregister the Hook, restart Explorer and exit the tray app before moving or removing files. Update or restore both binaries together and register again if desired. User settings are separate from the portable files.

[项目主页 / Project](https://github.com/xmtlzzz/Arem) · MIT
