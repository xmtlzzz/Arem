; Arem Windows x64 installer.
;
; Build with:
;   ISCC.exe /DSourceDir=<staged files> /DMyAppVersion=<version> /DOutputDir=<out> arem.iss
;
; Every integration action is current-user only. The installer deliberately runs
; without elevation so Arem's HKCU writes land in the invoking user's hive.

#ifndef MyAppVersion
  #define MyAppVersion "0.2.6"
#endif
#ifndef SourceDir
  #define SourceDir "..\target\dist"
#endif
#ifndef OutputDir
  #define OutputDir "..\target\installer"
#endif

#define MyAppName "Arem"
#define MyAppPublisher "xmtlzzz"
#define MyAppUrl "https://github.com/xmtlzzz/Arem"
#define MyAppExeName "arem-app.exe"
#define MyRuntimeExeName "arem-runtime.exe"

[Setup]
AppId={{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppUrl}
AppSupportURL={#MyAppUrl}
AppUpdatesURL={#MyAppUrl}/releases
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup
VersionInfoCopyright=MIT License
DefaultDirName={autopf}\Arem
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
AllowNoIcons=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Arem-{#MyAppVersion}-windows-x64-setup
SetupIconFile=..\assets\arem-app.ico
UninstallDisplayIcon={app}\arem-app.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
RestartApplications=no
SetupLogging=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "compiler:Default.isl,ChineseSimplified.isl"

[CustomMessages]
chinesesimplified.TaskGroupIntegration=资源管理器集成
english.TaskGroupIntegration=Explorer integration
chinesesimplified.TaskRegisterHook=注册右键菜单 Hook 并启用 Windows 11 经典菜单（仅当前用户，可随时还原）
english.TaskRegisterHook=Register the context-menu Hook and enable the Windows 11 classic menu (current user only, reversible)
chinesesimplified.TaskStartup=登录 Windows 时自动启动 Arem 常驻服务
english.TaskStartup=Start the Arem resident service when you sign in to Windows
chinesesimplified.TaskGroupShortcuts=快捷方式
english.TaskGroupShortcuts=Shortcuts
chinesesimplified.TaskDesktopIcon=创建桌面快捷方式
english.TaskDesktopIcon=Create a desktop shortcut
chinesesimplified.RunAremStudio=启动 Arem Studio
english.RunAremStudio=Launch Arem Studio
chinesesimplified.RunRestartExplorer=立即重启资源管理器使右键菜单生效（会短暂关闭文件夹窗口）
english.RunRestartExplorer=Restart Explorer now to activate the context menu (folder windows close briefly)
chinesesimplified.UninstallShortcut=卸载 Arem
english.UninstallShortcut=Uninstall Arem
chinesesimplified.StopResidentFailed=无法停止正在运行的 Arem 常驻进程（退出码 %1）。请先从托盘退出 Arem，然后再重试安装。
english.StopResidentFailed=Could not stop the running Arem resident process (exit code %1). Quit Arem from the tray and try again.
chinesesimplified.RemoveSettingsPrompt=是否同时删除 Arem 的个人配置？%n%n%1%n%n选择“否”将保留配置，重新安装后可继续使用。
english.RemoveSettingsPrompt=Remove your personal Arem settings as well?%n%n%1%n%nChoose No to keep the configuration for a future reinstall.

[Tasks]
Name: "registerhook"; Description: "{cm:TaskRegisterHook}"; GroupDescription: "{cm:TaskGroupIntegration}"; Flags: checkedonce
Name: "startup"; Description: "{cm:TaskStartup}"; GroupDescription: "{cm:TaskGroupIntegration}"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:TaskDesktopIcon}"; GroupDescription: "{cm:TaskGroupShortcuts}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\arem-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\arem-runtime.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\arem_hook.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\PORTABLE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\AREM-VERSION.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\SHA256SUMS.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Arem Studio"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallShortcut}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Arem Studio"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Arem"; ValueData: """{app}\{#MyRuntimeExeName}"" --runtime"; Tasks: startup; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#MyRuntimeExeName}"; Parameters: "--enable-classic-menu"; Tasks: registerhook; Flags: runhidden waituntilterminated
Filename: "{app}\{#MyRuntimeExeName}"; Parameters: "--register-hook"; Tasks: registerhook; Flags: runhidden waituntilterminated
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:RunAremStudio}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; Flags: nowait; Check: ShouldRelaunchAfterUpdate
Filename: "{app}\{#MyRuntimeExeName}"; Parameters: "--restart-explorer"; Description: "{cm:RunRestartExplorer}"; Tasks: registerhook; Flags: runhidden postinstall skipifsilent unchecked

[UninstallRun]
Filename: "{app}\{#MyRuntimeExeName}"; Parameters: "--stop-resident"; Flags: runhidden waituntilterminated; RunOnceId: "AremStopResident"
Filename: "{app}\{#MyRuntimeExeName}"; Parameters: "--unregister-hook"; Flags: runhidden waituntilterminated; RunOnceId: "AremUnregisterHook"

[Code]
function OpenProcess(dwDesiredAccess: DWORD; bInheritHandle: BOOL; dwProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(hHandle: THandle; dwMilliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(hObject: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

function WaitForTriggerProcess(ProcessId: Cardinal; TimeoutMs: Cardinal): Boolean;
var
  ProcessHandle: THandle;
begin
  Result := False;
  if ProcessId = 0 then
    Exit;
  ProcessHandle := OpenProcess($00100000, False, ProcessId);
  if ProcessHandle = 0 then
    Exit;
  try
    Result := WaitForSingleObject(ProcessHandle, TimeoutMs) = 0;
  finally
    CloseHandle(ProcessHandle);
  end;
end;

function ShouldRelaunchAfterUpdate: Boolean;
begin
  Result := (ExpandConstant('{param:AREM_RELAUNCH|0}') = '1') and WizardSilent;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
  RuntimeExe: String;
  WaitPid: Cardinal;
begin
  Result := '';
  ResultCode := -1;
  WaitPid := StrToIntDef(ExpandConstant('{param:AREM_WAIT_PID|0}'), 0);
  if WaitPid > 0 then
    WaitForTriggerProcess(WaitPid, 10000);
  RuntimeExe := ExpandConstant('{app}\{#MyRuntimeExeName}');
  if FileExists(RuntimeExe) then
  begin
    if (not Exec(RuntimeExe, '--stop-resident', '', SW_HIDE, ewWaitUntilTerminated, ResultCode))
      or (ResultCode <> 0) then
    begin
      Result := FmtMessage(CustomMessage('StopResidentFailed'), [IntToStr(ResultCode)]);
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  SettingsDir: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    SettingsDir := ExpandConstant('{userappdata}\Arem');
    if (not UninstallSilent) and DirExists(SettingsDir) then
    begin
      if MsgBox(FmtMessage(CustomMessage('RemoveSettingsPrompt'), [SettingsDir]),
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(SettingsDir, True, True, True);
      end;
    end;
  end;
end;
