# Arem · Windows 11 x64 便携版

## 先预览，再接管

1. 解压到固定目录，例如 `D:\Apps\Arem`。保持 `arem-app.exe`、`arem-runtime.exe` 和 `arem_hook.dll` 同目录：`arem-runtime.exe` 是不含 GPUI 图形栈的常驻服务，负责托盘、菜单和 IPC；`arem-app.exe` 负责 Studio 和按需兼容渲染。`Update-Arem.ps1` 会按 `SHA256SUMS.txt` 联合核对三个二进制及全部清单文件，也可以用 PowerShell 的 `Get-FileHash` 手动核对。
2. 双击 `arem-app.exe` 打开 Studio。首次打开可以直接预览菜单。配置保存在 `%APPDATA%\Arem\config.toml`，同一用户的不同副本共用这份配置和常驻实例。
3. 在「系统集成」检查 DLL 和命名管道，按需启用经典菜单、注册 Hook 并启用 Arem。注册仅针对当前用户。先完成文件操作，再点击「重启资源管理器」。任务栏会短暂消失，文件夹窗口可能关闭。
4. 在「原生菜单规则」选择是否精简重复命令。旧配置保留原有布局。任务栏空白处菜单需要在「系统集成」单独启用。按住 Ctrl + Shift 再右键可临时使用原菜单。
5. 若要编辑真实菜单，在「菜单检查器」点击「读取下一次右键」。60 秒内对文件或文件夹右键，展开目标子菜单，按 Esc 关闭。返回 Studio 选择项目并编辑，检查右侧预览，保存后生效。快照仅保存在当前窗口，清除或关闭窗口后释放。

## 右键应用管理（0.2.2 起）

从托盘打开 Studio，进入「右键应用管理」。先选文件和文件夹、桌面和空白处或新建菜单，再搜索应用名称。点「读取下一次右键」，在 60 秒内打开对应菜单。需要新建项时先展开系统的「新建」。按 Esc 关闭后，返回 Studio 检查标为「实测」的项目。关闭开关并保存，下一次打开 Arem 菜单时生效。要恢复时在「已隐藏」中打开开关再保存。

管理器只控制 Arem 中的原生菜单显示，不写入 Windows 注册表，不停用扩展。第三方命令按标题识别，同名项会一起变化。未显示的项目可以使用「菜单检查器」和原生规则精细调整。[识别范围和限制](https://github.com/xmtlzzz/Arem/blob/main/docs/menu-apps.md)

## 虚拟文件夹（0.2.1 起）

右键“此电脑”“回收站”等位置时可能没有磁盘路径。先在 Studio 的「虚拟目录」预览中检查回收站示例。需要扩展接管范围时，在「系统集成」注册当前版本的 Hook 后，再点击「启用虚拟文件夹」并确认。该项默认关闭，使用当前用户的 Windows Folder 关联，也会覆盖普通文件夹。具体哪些菜单可以接管由资源管理器决定。停用时点击「停用虚拟文件夹」即可，注销 Hook 也会移除该项。

只有明确选择「虚拟目录」的自定义菜单项或分组会在此场景显示。旧有文件命令不会自动应用到无路径的选区。

## 快速新建

在「自定义菜单 → 快速添加模板」点击「快速新建」并保存。右键文件夹或桌面空白处即可创建文件和文件夹。名称支持 `{date}`、`{time}` 和 `{guid}`，重名自动编号。预览新建命令不会写入磁盘。若要退回不支持新建动作的旧版本，先删除相应规则并保存，或还原升级前备份的配置。

## 菜单模块

在「系统集成 → 菜单模块」创建批量复制示例，在「多项」预览检查后保存。示例写入 `%APPDATA%\Arem\imports\batch-copy.toml`，不会覆盖同名文件。主配置只保存引用，备份时请同时复制 `imports` 目录。模块可包含外部命令，只加载可信文件。使用 `arem-app.exe --check-config <config.toml>` 可单独检查配置和启用的模块，退出码 0 表示读取成功。

## 运行模式和登录启动

双击主程序可打开带检查器的 Studio。`arem-runtime.exe --runtime` 是轻量常驻服务入口，负责托盘、菜单和 IPC；登录启动项直接指向 `"<安装目录>\arem-runtime.exe" --runtime`。若配置显式选择 GPUI 常驻模式（`native_renderer = "off"`）且同目录存在 `arem-app.exe`，运行时会委托给 `arem-app.exe --runtime`，否则留在轻量运行时。旧版登录项或手动执行的 `arem-app.exe --runtime` 在配置启用原生渲染且同目录存在 `arem-runtime.exe` 时仍会无缝委托给轻量运行时。两个入口都带有防循环保护，配置在启动期间变化也不会来回委托。`arem-app.exe --edit` 单独启动编辑器，保存时尝试通知常驻服务重载。需要检查真实菜单和响应时间时请用常驻服务的托盘打开 Studio。同时编辑同一配置会以后一次保存为准。

0.2.2 会按使用频率回收隐藏窗口。只预热、单次使用、连续使用的检查间隔分别为 4、12、30 秒。窗口全部关闭后会尝试释放图形设备，再空闲约 20 秒（连续使用时约 45 秒）后，常驻进程会交接给新的托盘实例，内存中的撤销历史和响应统计随之重置。存在未保存草稿、配置读取错误或执行中的文件任务时暂缓交接。交接期间右键可能短暂回到系统菜单。

从已验证的便携目录运行以下命令。登录启动只使用当前用户的 Run 项，不会自动注册 Explorer 扩展。三件套目录使用 `"<安装目录>\arem-runtime.exe" --runtime` 作为启动项，只有缺少 `arem-runtime.exe` 的旧单 EXE 目录才回退到 `"<安装目录>\arem-app.exe" --runtime`。`Enable` 会把同一目录已有的旧 `arem-app.exe --runtime` 项升级为运行时入口，`Disable` 可移除同一目录的两种入口；脚本拒绝覆盖或删除其他路径的同名项。将 `Status` 改为 `Enable` 开启或 `Disable` 关闭。

```powershell
.\Update-Arem.ps1 -InstallDir $PWD.Path -Startup Status
```

## 升级、回退和卸载

1. 保存 Studio 草稿，另行备份整个 `%APPDATA%\Arem`（含 `imports`）。如已注册 Hook，在旧版「系统集成」注销，完成文件操作后重启资源管理器，再从托盘退出。回退前也要执行这一步。
2. 从可信来源取得 ZIP 和配套的 `.zip.sha256`。对提供签名的版本，还要下载 `.zip.sha256.sig`。保留原名并放在同一目录，使用已信任的 `Update-Arem.ps1`。本地 `-Package` 检测到签名就会验证，签名错误时会停止。为了兼容旧包，缺少签名时仍可手动安装，此时哈希只能检查完整性。请勿通过删除签名绕过验证失败。
3. 在脚本所在目录打开 PowerShell 5.1 或更高版本，按实际目录和版本修改示例。先检查，确认后执行更新。记下输出的备份路径。

```powershell
$dir = 'D:\Portable Apps\Arem'
$zip = 'D:\Downloads\Arem-0.2.0-windows-x64.zip'
.\Update-Arem.ps1 -InstallDir $dir -Package $zip -VerifyOnly
$update = .\Update-Arem.ps1 -InstallDir $dir -Package $zip
$update.Backup
```

首次安装可执行 `.\Update-Arem.ps1 -InstallDir $dir -Package $zip -Install`，目标目录必须尚不存在，上级目录必须存在。检查覆盖 ZIP 哈希、清单内每个文件的 SHA-256、x64 EXE 和 DLL 类型，以及新包文件名与 `AREM-VERSION.txt` 的版本。旧版五文件包显示为 `legacy`。允许安装同版本的新构建。脚本需要目标目录和上级目录可写。仅检查时会创建并清理临时文件，不替换程序，也不测试独占写入。

三件套包包含 7 个受管文件，单 EXE 包包含 6 个，更早的 legacy 包包含 4 个。升级和回退前会检查全部受管文件（包括 `arem-runtime.exe`）是否被占用，先把旧文件移入同级备份并复核备份清单，再安装新文件并复核安装目录；任一文件校验或替换失败会自动恢复上一套完整组合，不会留下新旧混搭或孤立的 `arem-runtime.exe`。从三件套回退到单 EXE 或 legacy 包时，运行时会随旧文件一并移出。

已有完整便携包时可按需从 GitHub 获取最新稳定版。以下三条命令分别用于查询、下载校验、下载校验并更新。仅查询或没有更高版本时不下载。新版脚本在联网升级时要求有效的 ECDSA P-256 签名，并核对 GitHub 返回的 SHA-256、同名校验文件和包内清单。签名缺失或无效时会在解压前停止。脚本不会定期联网，也不会运行下载包中的脚本。

```powershell
.\Update-Arem.ps1 -InstallDir $dir -Latest -CheckOnly
.\Update-Arem.ps1 -InstallDir $dir -Latest -VerifyOnly
.\Update-Arem.ps1 -InstallDir $dir -Latest
```

更新将旧包文件移到同级 `Arem.backup-日期时间-标识` 目录，保留安装目录中的其他文件。脚本不会修改用户配置、注册表或运行中的进程。文件被占用时先关闭占用程序再重试。替换出错会尝试恢复，断电或强制中断后可能需要从备份手动恢复，切勿混用不同构建的 EXE 和 DLL。

需要回退时，完成第 1 步后执行以下命令。重新打开 PowerShell 后请用实际路径替换变量。回退也会备份当前程序。若旧版无法读取新配置，请同时还原之前备份的配置及模块。

```powershell
.\Update-Arem.ps1 -InstallDir $dir -RollbackFrom $update.Backup
```

完成更新或回退后，打开 Studio 检查预览，按需重新注册 Hook 并重启资源管理器。卸载时先禁用本路径的登录启动、注销 Hook、重启资源管理器并退出托盘，再执行 `.\Update-Arem.ps1 -InstallDir $dir -Uninstall`。脚本将清单内文件（含 `arem-runtime.exe`）移入同级备份目录，保留个人配置和其他文件。确认无误后可手动清理备份。如使用其他菜单扩展，请同时核对经典菜单设置。若希望脚本在移除文件前自动执行一键清理（注销 Hook、移除 Arem 登录启动项、停止常驻进程并重启资源管理器），可加 `-ForceCleanup`；该参数会在同目录存在 `arem-runtime.exe` 时调用 `arem-runtime.exe --cleanup`。

## Quick start

**System Integration → Menu modules** can create a batch copy example. Check the multiple selection preview, then save to apply. Include the neighboring `imports` folder when backing up or moving your settings.

Extract the complete archive to a permanent folder on Windows 11 x64. Open `arem-app.exe` for a preview. In System Integration, enable classic menus if needed, register the Hook, enable Arem and restart Explorer after finishing file operations. Hold Ctrl + Shift while right-clicking to bypass Arem.

Menu Inspector captures one Explorer menu for a read-only preview. Expand any submenus you need and dismiss the menu. Edit the resulting rules and save to apply. New configurations hide duplicates of available quick actions. Existing settings keep their layout.

Save your draft and back up the folder and `%APPDATA%\Arem\config.toml` before an upgrade. Unregister the Hook, restart Explorer and exit the tray app before moving or removing files. Update or restore both binaries together and register again if desired. User settings are separate from the portable files.

[项目主页 / Project](https://github.com/xmtlzzz/Arem) · MIT
