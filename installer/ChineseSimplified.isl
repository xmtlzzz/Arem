; *** Arem bundled Simplified Chinese language file for Inno Setup 6 ***
;
; This file is shipped with Arem so the installer never depends on a separate
; unofficial Inno Setup translation download. It overrides the messages used by
; the Arem wizard and uninstaller; Inno Setup's Default.isl remains the base
; language file, so any message not translated here still has a safe fallback.
;
; Encoding: UTF-8 with BOM (required for non-ASCII text in Inno Setup 6).

[LangOptions]
LanguageName=简体中文
LanguageID=$0804
LanguageCodePage=936

[Messages]
SetupAppTitle=安装程序
SetupWindowTitle=安装 - %1
UninstallAppTitle=卸载
UninstallAppFullTitle=卸载 %1
InformationTitle=信息
ConfirmTitle=确认
ErrorTitle=错误
SetupLdrStartupMessage=这将安装 %1。是否继续？
LdrCannotCreateTemp=无法创建临时文件。安装已中止。
LdrCannotExecTemp=无法执行临时目录中的文件。安装已中止。
SetupFileMissing=安装文件 %1 丢失。请修正此问题后重新运行安装程序。
SetupFileCorrupt=安装文件已损坏。请获取一个新的安装程序副本。
SetupFileCorruptOrWrongVer=安装文件已损坏，或与本安装程序版本不兼容。请获取一个新的安装程序副本。
InvalidParameter=无效的命令行参数：%1
SetupAlreadyRunning=安装程序已在运行。
WindowsVersionNotSupported=此程序要求 Windows %1 或更新版本。
WindowsServicePackRequired=此程序要求 %1 Service Pack %2 或更新版本。
NotOnThisPlatform=此程序无法在 %1 上运行。
OnlyOnThisPlatform=此程序只能在 %1 上运行。
OnlyOnTheseArchitectures=此程序只能安装在以下架构的 Windows 上：%1
WinVersionTooLowError=此程序要求 Windows %1 或更新版本。
WinVersionTooHighError=此程序无法安装在 Windows %1 或更新版本上。
AdminPrivilegesRequired=必须以管理员身份登录才能安装此程序。
PowerUserPrivilegesRequired=必须以管理员或 Power Users 组成员身份登录才能安装此程序。
SetupAppRunningError=安装程序检测到 %1 正在运行。请关闭它的所有实例，然后单击“确定”继续，或单击“取消”退出。
UninstallAppRunningError=卸载程序检测到 %1 正在运行。请关闭它的所有实例，然后单击“确定”继续，或单击“取消”退出。

SelectLanguageTitle=选择安装语言
SelectLanguageLabel=选择安装时使用的语言。

WelcomeLabel1=欢迎使用 [name] 安装向导
WelcomeLabel2=这将把 [name/ver] 安装到你的计算机。%n%n建议在继续之前关闭其他应用程序。
WizardLicense=许可协议
LicenseLabel=继续安装前，请阅读以下重要信息。
LicenseLabel3=请阅读以下许可协议。安装本软件前必须接受此协议。
LicenseAccepted=我接受此协议(&A)
LicenseNotAccepted=我不接受此协议(&D)
WizardSelectDir=选择目标位置
SelectDirDesc=将 [name] 安装到哪里？
SelectDirLabel3=安装程序将把 [name] 安装到以下文件夹。
SelectDirBrowseLabel=单击“下一步”继续。如需选择其他文件夹，请单击“浏览”。
DiskSpaceMBLabel=至少需要 [mb] MB 的可用磁盘空间。
WizardSelectTasks=选择附加任务
SelectTasksDesc=希望安装程序执行哪些附加任务？
SelectTasksLabel2=请选择安装 [name] 时要执行的附加任务，然后单击“下一步”。
WizardSelectProgramGroup=选择开始菜单文件夹
SelectStartMenuFolderDesc=安装程序应在哪里创建程序快捷方式？
SelectStartMenuFolderLabel3=安装程序将在以下开始菜单文件夹中创建程序快捷方式。
SelectStartMenuFolderBrowseLabel=单击“下一步”继续。如需选择其他文件夹，请单击“浏览”。
ReadyLabel1=准备安装 [name]
ReadyLabel2a=单击“安装”开始安装，或单击“上一步”检查或更改设置。
ReadyLabel2b=单击“安装”开始安装。
ReadyMemoDir=目标位置：
ReadyMemoType=安装类型：
ReadyMemoGroup=开始菜单文件夹：
ReadyMemoTasks=附加任务：
WizardPreparing=正在准备安装
PreparingDesc=安装程序正在准备安装 [name]。
PreviousInstallNotCompleted=先前安装/卸载 [name] 未完成。需要重启计算机才能完成该操作。%n%n重启后，请重新运行安装程序以完成 [name] 的安装。
CannotContinue=安装程序无法继续。请单击“取消”退出。
ApplicationsFound=以下应用程序正在使用安装程序需要更新的文件。建议允许安装程序关闭这些应用程序。
ApplicationsFound2=以下应用程序正在使用安装程序需要更新的文件。建议允许安装程序关闭这些应用程序。安装完成后，安装程序将尝试重新启动它们。
CloseApplications=自动关闭应用程序(&C)
DontCloseApplications=不关闭应用程序(&D)
ErrorCloseApplications=安装程序无法关闭所有应用程序。建议在继续之前关闭所有使用安装程序需要更新文件的应用程序。
WizardInstalling=正在安装
InstallingLabel=正在安装 [name]，请稍候。
FinishedHeadingLabel=[name] 安装完成
FinishedLabelNoIcons=[name] 已安装到你的计算机。
FinishedLabel=[name] 已安装到你的计算机。可以通过选择已安装的程序图标来运行它。
ClickFinish=单击“完成”退出安装程序。
FinishedRestartLabel=要完成 [name] 的安装，必须重新启动计算机。是否立即重新启动？
FinishedRestartMessage=要完成 [name] 的安装，必须重新启动计算机。%n%n是否立即重新启动？
ShowReadmeCheck=是，查看自述文件
YesRadio=是(&Y)
NoRadio=否(&N)
RunEntryExec=运行 %1
RunEntryShellExec=打开 %1

ButtonBack=< 上一步(&B)
ButtonNext=下一步(&N) >
ButtonInstall=安装(&I)
ButtonOK=确定
ButtonCancel=取消
ButtonYes=是(&Y)
ButtonNo=否(&N)
ButtonFinish=完成(&F)
ButtonBrowse=浏览(&B)...
ButtonWizardBrowse=浏览(&R)...
ButtonNewFolder=新建文件夹(&M)

FileNotInDir2=文件“%1”不在“%2”中。请选择另一个文件。
SelectDirectoryLabel=请指定下一张磁盘的位置。
ChangeDiskTitle=请更换磁盘

UninstallNotFound=文件“%1”不存在。无法卸载。
UninstallOpenError=无法打开文件“%1”。无法卸载。
UninstallUnsupportedVer=此版本的卸载程序无法识别卸载日志文件“%1”。无法卸载。
UninstallUnknownEntry=卸载日志中有一个未知条目（%1）。
ConfirmUninstall=确定要完全删除 %1 及其所有组件吗？
UninstallOnlyOnWin64=此安装程序只能在 64 位 Windows 上卸载。
OnlyAdminCanUninstall=只有管理员才能卸载此程序。
UninstallStatusLabel=正在删除 %1，请稍候。
UninstalledAll=%1 已成功卸载。
UninstalledMost=%1 卸载完成。%n%n某些项目无法删除，需要手动移除。
UninstalledAndNeedsRestart=要完成 %1 的卸载，必须重新启动计算机。%n%n是否立即重新启动？
UninstallDataCorrupted=“%1”文件已损坏。无法卸载。
ConfirmDeleteSharedFileTitle=删除共享文件？
ConfirmDeleteSharedFile2=系统指示以下共享文件不再被其他程序使用。是否删除这些文件？%n%n如果删除后仍有程序使用这些文件，这些程序可能无法正常工作。如果不确定，请选择“否”。

ErrorCreatingDir=安装程序无法创建目录“%1”。
ErrorChangingAttr=无法更改文件“%1”的属性。
ErrorOpeningReadme=无法打开自述文件。
ErrorReadingSource=尝试读取下列源文件时出错：
ErrorCopying=尝试复制下列文件时出错：
ErrorExecutingProgram=无法执行文件：%n%1
ErrorDownloading=下载“%1”时出错。%n%n%2
ErrorDownloadAborted=下载已中止。
ErrorDownloadFailed=下载“%1”失败。
ErrorFileSize=文件大小与预期值不符。%n%n%1
ErrorExtracting=解压文件“%1”时出错。%n%n%2
ErrorRegOpenKey=打开注册表键“%1”时出错。%n%n%2
ErrorRegCreateKey=创建注册表键“%1”时出错。%n%n%2
ErrorRegWriteKey=写入注册表键“%1”时出错。%n%n%2
ErrorIniEntry=在文件“%1”中写入 INI 条目时出错。
ErrorReplacingExistingFile=尝试替换已存在的文件时出错：
ErrorRenamingTemp=尝试重命名下列目标目录中的一个文件时出错：
ErrorRegisterServer=无法注册 DLL/OCX：%1
ErrorRegSvr32Failed=RegSvr32 失败；退出代码 %1。
ErrorRegisterTypeLib=无法注册类型库：%1
