#Requires -Version 5.1
# Static installer contract checks that do not require Inno Setup. With
# -CompileSmoke, a real ISCC compile is attempted when ISCC.exe is available.
[CmdletBinding()]
param([switch] $CompileSmoke)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$script:failures = @()

function Add-Failure([string] $Message) {
    $script:failures += $Message
}

function Assert-True([bool] $Condition, [string] $Message) {
    if (!$Condition) { Add-Failure $Message }
}

function Assert-PowerShellSyntax([string] $Path) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Missing PowerShell script: $Path" }
    $tokens = $null
    $errors = $null
    $null = [System.Management.Automation.Language.Parser]::ParseFile(
        $Path, [ref] $tokens, [ref] $errors)
    if ($errors -and $errors.Count -gt 0) {
        throw "PowerShell syntax error in $Path : $($errors[0].Message)"
    }
}

function Read-Utf8Text([string] $Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $offset = 0
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
        $offset = 3
    }
    return [Text.Encoding]::UTF8.GetString($bytes, $offset, $bytes.Length - $offset)
}

function Get-WorkspaceVersion {
    $cargo = Read-Utf8Text (Join-Path $root 'Cargo.toml')
    $section = [regex]::Match($cargo, '(?ms)^\[workspace\.package\]\s*(.*?)(?=^\[|\Z)')
    if (!$section.Success) { throw 'Cargo.toml has no [workspace.package] section' }
    $version = [regex]::Match($section.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"')
    if (!$version.Success) { throw 'Cannot read the workspace version' }
    return $version.Groups[1].Value
}

function Assert-IssDirective([string] $Text, [string] $Name, [string] $Value) {
    $pattern = '(?m)^\s*' + [regex]::Escape($Name) + '\s*=\s*' + [regex]::Escape($Value) + '\s*$'
    Assert-True ([regex]::IsMatch($Text, $pattern)) "arem.iss: expected $Name=$Value"
}

function Find-Iscc {
    $command = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($command -and $command.Source) { return $command.Source }
    $candidates = @()
    if (${env:ProgramFiles(x86)}) {
        $candidates += (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe')
    }
    if ($env:ProgramFiles) {
        $candidates += (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    }
    if ($env:LOCALAPPDATA) {
        $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    return $null
}

$version = Get-WorkspaceVersion

# 1. PowerShell parser checks.
foreach ($relative in @(
        'scripts\package-installer.ps1',
        'scripts\test-installer.ps1',
        'scripts\package-windows.ps1',
        'scripts\package-lean.ps1',
        'scripts\Update-Arem.ps1',
        'scripts\test-portable-update.ps1')) {
    Assert-PowerShellSyntax (Join-Path $root $relative)
}

# 2. Inno Setup script safety and lifecycle contract.
$issPath = Join-Path $root 'installer\arem.iss'
if (!(Test-Path -LiteralPath $issPath -PathType Leaf)) { throw 'Missing installer\arem.iss' }
$issBytes = [IO.File]::ReadAllBytes($issPath)
Assert-True ($issBytes.Length -ge 3 -and $issBytes[0] -eq 0xEF -and $issBytes[1] -eq 0xBB -and $issBytes[2] -eq 0xBF) `
    'arem.iss: UTF-8 BOM is required for the Chinese custom messages'
$iss = Read-Utf8Text $issPath

Assert-IssDirective $iss 'PrivilegesRequired' 'lowest'
Assert-IssDirective $iss 'DefaultDirName' '{autopf}\Arem'
Assert-IssDirective $iss 'ArchitecturesAllowed' 'x64compatible'
Assert-IssDirective $iss 'ArchitecturesInstallIn64BitMode' 'x64compatible'
Assert-IssDirective $iss 'SetupIconFile' '..\assets\arem-app.ico'
Assert-IssDirective $iss 'UninstallDisplayIcon' '{app}\arem-app.exe'
Assert-IssDirective $iss 'Compression' 'lzma2/ultra64'
Assert-IssDirective $iss 'SolidCompression' 'yes'
Assert-IssDirective $iss 'WizardStyle' 'modern'
Assert-True ($iss.Contains('AppId={{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}')) `
    'arem.iss: stable AppId mismatch'
Assert-True (![regex]::IsMatch($iss, '(?m)^\s*PrivilegesRequired\s*=\s*admin\s*$')) `
    'arem.iss: installer must never require elevation'

$issLines = $iss -split "`r?`n"
$hookLine = @($issLines | Where-Object { $_ -match 'Source:.*arem_hook\.dll' }) | Select-Object -First 1
Assert-True ($hookLine -and $hookLine -notmatch '\brestartreplace\b' -and $hookLine -match '\buninsrestartdelete\b') `
    'arem.iss: per-user Hook upgrades must not depend on reboot replacement'
Assert-True ($iss.IndexOf($hookLine) -lt $iss.IndexOf('Source: "{#SourceDir}\arem-app.exe"')) `
    'arem.iss: install the Hook before replacing executables'
foreach ($binary in @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll')) {
    Assert-True ([regex]::IsMatch($iss, '(?m)^Source:.*' + [regex]::Escape($binary))) `
        "arem.iss: missing payload $binary"
}
foreach ($document in @('LICENSE', 'PORTABLE.md', 'AREM-VERSION.txt', 'SHA256SUMS.txt')) {
    Assert-True ([regex]::IsMatch($iss, '(?m)^Source:.*' + [regex]::Escape($document))) `
        "arem.iss: missing payload $document"
}
Assert-True (Test-Path -LiteralPath (Join-Path $root 'assets\arem-app.ico') -PathType Leaf) `
    'assets\arem-app.ico is missing'

# Tasks and shortcuts.
$registerTask = @($issLines | Where-Object { $_ -match '^\s*Name:\s*"registerhook"' }) | Select-Object -First 1
$startupTask = @($issLines | Where-Object { $_ -match '^\s*Name:\s*"startup"' }) | Select-Object -First 1
$desktopTask = @($issLines | Where-Object { $_ -match '^\s*Name:\s*"desktopicon"' }) | Select-Object -First 1
Assert-True ($registerTask -and $registerTask -match 'checkedonce') 'arem.iss: registerhook must default checked'
Assert-True ($startupTask -and $startupTask -match 'checkedonce') 'arem.iss: startup must default checked'
Assert-True ($desktopTask -and $desktopTask -match 'unchecked') 'arem.iss: desktopicon must default unchecked'
Assert-True ($iss -match '"\{group\}\\Arem Studio"') 'arem.iss: missing Start Menu Arem Studio shortcut'
Assert-True ($iss -match '\{uninstallexe\}') 'arem.iss: missing uninstall shortcut'
Assert-True ($iss -match 'Tasks:\s*desktopicon') 'arem.iss: desktop shortcut is not task-bound'

# Current-user startup registration.
$startupLine = @($issLines | Where-Object { $_ -match 'ValueName:\s*"Arem"' }) | Select-Object -First 1
Assert-True ($startupLine -and
    $startupLine -match 'Root:\s*HKCU' -and
    $startupLine -match '--runtime' -and
    $startupLine -match 'uninsdeletevalue' -and
    ($startupLine -match [regex]::Escape('{#MyRuntimeExeName}') -or $startupLine -match 'arem-runtime\.exe') -and
    $startupLine -notmatch 'MyAppExeName' -and
    $startupLine -notmatch 'arem-app\.exe') `
    'arem.iss: startup Run entry must target arem-runtime.exe with HKCU, --runtime, uninsdeletevalue'

# Lifecycle CLI calls and ordering.
Assert-True ([regex]::Matches($iss, '--stop-resident').Count -ge 2) `
    'arem.iss: --stop-resident must run before install and uninstall'
Assert-True ($iss -match '--register-hook') 'arem.iss: missing --register-hook'
Assert-True ($iss -match '--unregister-hook') 'arem.iss: missing --unregister-hook'
Assert-True ($iss -match '--enable-classic-menu') 'arem.iss: missing --enable-classic-menu'
Assert-True ($iss -match '--restart-explorer') 'arem.iss: missing --restart-explorer'
Assert-True ($iss -match 'function PrepareToInstall\s*\(\s*var NeedsRestart: Boolean\s*\):\s*String') `
    'arem.iss: missing PrepareToInstall'
Assert-True ($iss.IndexOf('--enable-classic-menu') -lt $iss.IndexOf('--register-hook')) `
    'arem.iss: classic menu must be enabled before registering the Hook'

# In-place update handoff: wait for the Studio process, then relaunch only for
# the silent installed-mode upgrade. Interactive portable installs must not
# start arem-app.exe twice.
Assert-True ($iss -match 'AREM_WAIT_PID') 'arem.iss: missing AREM_WAIT_PID handoff'
Assert-True ($iss -match 'AREM_RELAUNCH') 'arem.iss: missing AREM_RELAUNCH handoff'
Assert-True ([regex]::IsMatch($iss, '(?m)^function\s+ShouldRelaunchAfterUpdate\s*:\s*Boolean\s*;\s*$')) `
    'arem.iss: missing ShouldRelaunchAfterUpdate'
Assert-True ($iss -match 'WizardSilent') `
    'arem.iss: ShouldRelaunchAfterUpdate must require a silent install'
Assert-True ($iss -match 'WaitForTriggerProcess\s*\(') `
    'arem.iss: missing WaitForTriggerProcess helper'
Assert-True ($iss -match 'OpenProcess\(\$00100000') `
    'arem.iss: the wait helper must open the process with SYNCHRONIZE'
Assert-True ($iss -match 'WaitForSingleObject\(ProcessHandle,\s*TimeoutMs\)\s*=\s*0') `
    'arem.iss: the wait helper must use WaitForSingleObject'
Assert-True ($iss -match 'WaitForTriggerProcess\(WaitPid,\s*10000\)') `
    'arem.iss: the old Studio process must be awaited for at most 10 seconds'

$prepareToInstall = [regex]::Match($iss,
    '(?ms)^function\s+PrepareToInstall\s*\(.*?\Z').Value
$waitIndex = $prepareToInstall.IndexOf('AREM_WAIT_PID')
$prepareStopIndex = $prepareToInstall.IndexOf('--stop-resident')
Assert-True ($waitIndex -ge 0 -and $prepareStopIndex -gt $waitIndex) `
    'arem.iss: PrepareToInstall must wait for AREM_WAIT_PID before --stop-resident'

$relaunchLine = @($issLines | Where-Object {
        $_ -match '^Filename:' -and $_ -match 'ShouldRelaunchAfterUpdate'
    }) | Select-Object -First 1
Assert-True ($relaunchLine -and
    $relaunchLine -match 'Check:\s*ShouldRelaunchAfterUpdate' -and
    $relaunchLine -match 'nowait' -and
    $relaunchLine -notmatch 'skipifsilent') `
    'arem.iss: silent update relaunch entry contract mismatch'

$uninstallSection = [regex]::Match($iss, '(?ms)^\[UninstallRun\](.*?)(?=^\[|\Z)').Groups[1].Value
$stopIndex = $uninstallSection.IndexOf('--stop-resident')
$unregisterIndex = $uninstallSection.IndexOf('--unregister-hook')
Assert-True ($stopIndex -ge 0 -and $unregisterIndex -gt $stopIndex) `
    'arem.iss: uninstall must stop the resident before unregistering the Hook'

$restartLine = @($issLines | Where-Object { $_ -match '--restart-explorer' }) | Select-Object -First 1
Assert-True ($restartLine -and $restartLine -match 'Tasks:\s*registerhook' -and
    $restartLine -match 'postinstall' -and $restartLine -match 'skipifsilent' -and
    $restartLine -match 'unchecked') 'arem.iss: Explorer restart entry contract mismatch'

# Uninstall settings prompt (default No).
Assert-True ($iss -match 'procedure CurUninstallStepChanged\s*\(CurUninstallStep: TUninstallStep\)') `
    'arem.iss: missing CurUninstallStepChanged'
Assert-True ($iss -match 'usPostUninstall') 'arem.iss: settings prompt must run after file removal'
Assert-True ($iss -match "ExpandConstant\('\{userappdata\}\\Arem'\)") `
    'arem.iss: settings prompt must target %APPDATA%\Arem'
Assert-True ($iss -match 'MB_DEFBUTTON2' -and $iss -match 'MB_YESNO') `
    'arem.iss: settings prompt must default to No'
Assert-True ($iss -match 'UninstallSilent') 'arem.iss: settings prompt must skip silent uninstall'

# Languages and custom messages.
$languageSection = [regex]::Match($iss, '(?ms)^\[Languages\](.*?)(?=^\[|\Z)').Groups[1].Value
Assert-True ($languageSection -match 'compiler:Default\.isl,ChineseSimplified\.isl') `
    'arem.iss: Simplified Chinese must use the bundled ISL over Default.isl'
Assert-True ($languageSection -match 'compiler:Default\.isl') `
    'arem.iss: English language entry is missing'

$custom = @{}
foreach ($match in [regex]::Matches($iss, '(?m)^(chinesesimplified|english)\.([A-Za-z0-9_]+)\s*=')) {
    $language = $match.Groups[1].Value
    $name = $match.Groups[2].Value
    if (!$custom.ContainsKey($name)) { $custom[$name] = @{} }
    $custom[$name][$language] = $true
}
$referenced = @{}
foreach ($match in [regex]::Matches($iss, '\{cm:([A-Za-z0-9_]+)')) {
    $referenced[$match.Groups[1].Value] = $true
}
foreach ($match in [regex]::Matches($iss, "CustomMessage\('([A-Za-z0-9_]+)'\)")) {
    $referenced[$match.Groups[1].Value] = $true
}
foreach ($name in $referenced.Keys) {
    Assert-True ($custom.ContainsKey($name)) "arem.iss: undefined custom message $name"
    if ($custom.ContainsKey($name)) {
        Assert-True ($custom[$name].ContainsKey('chinesesimplified')) `
            "arem.iss: custom message $name has no Simplified Chinese text"
        Assert-True ($custom[$name].ContainsKey('english')) `
            "arem.iss: custom message $name has no English text"
    }
}

# 3. Bundled Simplified Chinese language file (UTF-8 BOM + valid messages).
$islPath = Join-Path $root 'installer\ChineseSimplified.isl'
if (!(Test-Path -LiteralPath $islPath -PathType Leaf)) { throw 'Missing installer\ChineseSimplified.isl' }
$islBytes = [IO.File]::ReadAllBytes($islPath)
Assert-True ($islBytes.Length -ge 3 -and $islBytes[0] -eq 0xEF -and $islBytes[1] -eq 0xBB -and $islBytes[2] -eq 0xBF) `
    'ChineseSimplified.isl: UTF-8 BOM is missing'
$isl = Read-Utf8Text $islPath
Assert-True (!$isl.Contains([char] 0xFFFD)) 'ChineseSimplified.isl: invalid UTF-8 sequence'
Assert-True ($isl -match '(?m)^\[LangOptions\]\s*$') 'ChineseSimplified.isl: missing [LangOptions]'
Assert-True ($isl -match '(?m)^LanguageName=[^\r\n]*[\u4e00-\u9fff]') 'ChineseSimplified.isl: LanguageName mismatch'
Assert-True ($isl -match '(?m)^LanguageCodePage=936\s*$') 'ChineseSimplified.isl: expected code page 936'
Assert-True ($isl -match '(?m)^\[Messages\]\s*$') 'ChineseSimplified.isl: missing [Messages]'
Assert-True ($isl -match '(?m)^SetupAppTitle=.+$') 'ChineseSimplified.isl: SetupAppTitle is missing'
Assert-True ($isl -match '[\u4e00-\u9fff]') 'ChineseSimplified.isl: no Chinese text found'

# 4. Version alignment across source, docs and site.
$lock = Read-Utf8Text (Join-Path $root 'Cargo.lock')
foreach ($crate in @('arem-app', 'arem-core', 'arem-hook', 'arem-runtime', 'arem-win')) {
    $pattern = '(?ms)\[\[package\]\]\s+name = "' + [regex]::Escape($crate) +
        '"\s+version = "([^"]+)"'
    $match = [regex]::Match($lock, $pattern)
    Assert-True ($match.Success) "Cargo.lock: missing package $crate"
    if ($match.Success) {
        Assert-True ($match.Groups[1].Value -eq $version) `
            "Cargo.lock: $crate is $($match.Groups[1].Value), expected $version"
    }
}

$installerName = "Arem-$version-windows-x64-setup.exe"
$portableName = "Arem-$version-windows-x64.zip"
$readme = Read-Utf8Text (Join-Path $root 'README.md')
$readmeEn = Read-Utf8Text (Join-Path $root 'README.en.md')
foreach ($document in @(@{ Name = 'README.md'; Text = $readme }, @{ Name = 'README.en.md'; Text = $readmeEn })) {
    Assert-True ($document.Text.Contains("releases/tag/v$version")) `
        "$($document.Name): release tag is not v$version"
    Assert-True ($document.Text.Contains($installerName)) `
        "$($document.Name): missing $installerName"
    Assert-True ($document.Text.Contains($portableName)) `
        "$($document.Name): missing $portableName"
}

$siteIndex = Read-Utf8Text (Join-Path $root 'site\index.html')
$siteI18n = Read-Utf8Text (Join-Path $root 'site\i18n.js')
Assert-True ($siteIndex.Contains($installerName)) "site\index.html: missing $installerName"
Assert-True ($siteIndex.Contains($portableName)) "site\index.html: missing $portableName"
Assert-True ($siteIndex.Contains("releases/tag/v$version")) "site\index.html: release tag is not v$version"
Assert-True ($siteIndex.Contains("<span data-current class=`"brand-version`">$version</span>")) `
    "site\index.html: brand version is not $version"
# Both dictionaries now take the release number from the brand at runtime.
foreach ($key in 'hero.eyebrow', 'hero.download', 'hero.portable', 'cta.title') {
    $pattern = '(?m)^\s*"' + [regex]::Escape($key) + '": [^\r\n]*v\{version\}'
    Assert-True ([regex]::Matches($siteI18n, $pattern).Count -eq 2) `
        "site\i18n.js: $key must use the current version in both languages"
}
$siteApp = Read-Utf8Text (Join-Path $root 'site\app.js')
Assert-True ($siteApp.Contains('$(".brand-version").textContent.trim()') -and
             $siteApp.Contains('value.replace("{version}", VERSION)')) `
    "site\app.js: release labels must use the brand version"

$gettingStarted = Read-Utf8Text (Join-Path $root 'docs\getting-started.md')
Assert-True ($gettingStarted.Contains($installerName)) `
    "docs\getting-started.md: missing $installerName"
Assert-True ($gettingStarted.Contains($portableName)) `
    "docs\getting-started.md: missing $portableName"

function Test-HookUpgrade(
    [string] $Compiler, [string] $SmokeRoot, [string] $Source, [string] $Output,
    [string] $PreviousHook = "$env:SystemRoot\System32\version.dll"
) {
    # Use the real file list and Pascal code, without touching the user's Arem
    # registration, shortcuts, running processes or uninstall record.
    $fixture = Join-Path $SmokeRoot 'isolated.iss'
    $text = $iss.Substring(0, $iss.IndexOf('[Icons]')) + $iss.Substring($iss.IndexOf('[Code]'))
    $text = $text.Replace('SetupLogging=yes', "Uninstallable=no`r`nUsePreviousAppDir=no")
    $text = $text.Replace('..\assets\arem-app.ico', (Join-Path $root 'assets\arem-app.ico'))
    $text = $text.Replace('AppId={{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}', 'AppId=AremInstallerSmoke')
    if ($text -match '(?m)^\[(Run|Icons|Registry|UninstallRun)\]' -or
        !$text.Contains('Uninstallable=no') -or !$text.Contains('AppId=AremInstallerSmoke')) {
        throw 'Installer fixture is not isolated'
    }
    Copy-Item -LiteralPath $islPath -Destination $SmokeRoot
    [IO.File]::WriteAllText($fixture, $text, [Text.UTF8Encoding]::new($true))
    & $Compiler /Q "/DSourceDir=$Source" "/DMyAppVersion=$version" "/DOutputDir=$Output" $fixture
    if ($LASTEXITCODE) { throw 'Could not build isolated installer' }

    if (!('AremInstallerTest.Library' -as [type])) {
        Add-Type -Namespace AremInstallerTest -Name Library -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
public static extern System.IntPtr LoadLibrary(string file);
[System.Runtime.InteropServices.DllImport("kernel32.dll")]
public static extern bool FreeLibrary(System.IntPtr module);
"@
    }
    $setup = Join-Path $Output $installerName
    foreach ($case in 'loaded', 'locked', 'abort') {
        $dir = Join-Path $SmokeRoot "upgrade $case"
        $null = New-Item -ItemType Directory -Path $dir
        $hook = Join-Path $dir 'arem_hook.dll'
        $app = Join-Path $dir 'arem-app.exe'
        Copy-Item -LiteralPath $PreviousHook -Destination $hook
        [IO.File]::WriteAllText($app, 'previous')
        $old = (Get-FileHash -LiteralPath $hook).Hash
        $retired = "$hook.arem-retired-" + (Get-FileHash $app).Hash.ToLowerInvariant()
        $unrelated = "$hook.arem-retired-" + ('0' * 64)
        Copy-Item -LiteralPath $app -Destination $retired
        Copy-Item -LiteralPath $app -Destination $unrelated
        $handle = [IntPtr]::Zero
        $lock = $null
        try {
            if ($case -eq 'loaded') {
                $handle = [AremInstallerTest.Library]::LoadLibrary($hook)
                if ($handle -eq [IntPtr]::Zero) { throw 'Could not load the fixture DLL' }
                try { [IO.File]::Delete($hook); throw 'Expected a mapped image' }
                catch [UnauthorizedAccessException] { }
            } else {
                $target = if ($case -eq 'locked') { $hook } else { $app }
                $lock = [IO.File]::Open($target, 'Open', 'Read', 'Read')
            }
            $argsList = @('/SP-', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART',
                "/DIR=`"$dir`"", "/LOG=`"$dir.log`"")
            $proc = Start-Process -FilePath $setup -ArgumentList $argsList -WindowStyle Hidden -PassThru -Wait
            if ($case -eq 'loaded') {
                if ($proc.ExitCode -ne 0) { throw "Loaded DLL upgrade failed: $($proc.ExitCode)" }
                $mapped = "$hook.arem-retired-" + $old.ToLowerInvariant()
                if (!(Test-Path -LiteralPath $mapped) -or (Test-Path -LiteralPath $retired) -or
                    !(Test-Path -LiteralPath $unrelated)) { throw 'Incorrect cleanup of retired images' }
                foreach ($name in 'arem_hook.dll', 'arem-app.exe', 'arem-runtime.exe') {
                    if ((Get-FileHash -LiteralPath (Join-Path $dir $name)).Hash -ne
                        (Get-FileHash -LiteralPath (Join-Path $Source $name)).Hash) { throw "Incorrect $name" }
                }
            } elseif ($proc.ExitCode -eq 0 -or (Get-FileHash -LiteralPath $hook).Hash -ne $old -or
                [IO.File]::ReadAllText($app) -ne 'previous') {
                throw "Failed upgrade did not preserve the old files ($case)"
            }
            Write-Output "Isolated installer check passed: $case (exit $($proc.ExitCode))"
        } catch {
            if (Test-Path -LiteralPath "$dir.log") { Get-Content -LiteralPath "$dir.log" -Tail 30 }
            throw
        } finally {
            if ($lock) { $lock.Dispose() }
            if ($handle -ne [IntPtr]::Zero) { $null = [AremInstallerTest.Library]::FreeLibrary($handle) }
        }
    }
}

# 5. Optional real compile smoke. Builds with placeholder payload files.
if ($CompileSmoke) {
    $iscc = Find-Iscc
    if (!$iscc) {
        Write-Warning 'ISCC.exe was not found; skipping the optional compile smoke test.'
    } else {
        $smokeRoot = Join-Path ([IO.Path]::GetTempPath()) ('Arem-installer-smoke-' + [guid]::NewGuid().ToString('N'))
        $stage = Join-Path $smokeRoot 'stage'
        $out = Join-Path $smokeRoot 'out'
        $null = New-Item -ItemType Directory -Path $stage, $out
        try {
            $bytes = New-Object byte[] 512
            $bytes[0] = 0x4D
            $bytes[1] = 0x5A
            $bytes[60] = 0x40
            $bytes[64] = 0x50
            $bytes[65] = 0x45
            foreach ($name in @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll')) {
                [IO.File]::WriteAllBytes((Join-Path $stage $name), $bytes)
            }
            Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $stage
            Copy-Item -LiteralPath (Join-Path $root 'docs\PORTABLE.md') -Destination $stage
            Set-Content -LiteralPath (Join-Path $stage 'AREM-VERSION.txt') -Value $version -Encoding ascii
            $manifest = foreach ($name in @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md', 'AREM-VERSION.txt')) {
                $hash = (Get-FileHash -LiteralPath (Join-Path $stage $name) -Algorithm SHA256).Hash
                "$hash  $name"
            }
            Set-Content -LiteralPath (Join-Path $stage 'SHA256SUMS.txt') -Value $manifest -Encoding ascii
            & $iscc "/DSourceDir=$stage" "/DMyAppVersion=$version" "/DOutputDir=$out" (Join-Path $root 'installer\arem.iss')
            if ($LASTEXITCODE) { throw "ISCC compile smoke failed with exit code $LASTEXITCODE" }
            $setup = Join-Path $out "Arem-$version-windows-x64-setup.exe"
            if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { throw 'ISCC compile smoke produced no setup' }
            Write-Output "Compile smoke produced $setup"
            Test-HookUpgrade $iscc $smokeRoot $stage $out
        } finally {
            if (Test-Path -LiteralPath $smokeRoot) {
                $resolved = (Resolve-Path -LiteralPath $smokeRoot).Path
                if ([IO.Path]::GetFileName($resolved) -match '^Arem-installer-smoke-[0-9a-f]{32}$') {
                    Remove-Item -LiteralPath $resolved -Recurse -Force
                }
            }
        }
    }
}

if ($script:failures.Count -gt 0) {
    foreach ($failure in $script:failures) { Write-Output "FAIL: $failure" }
    throw "$($script:failures.Count) installer contract check(s) failed"
}
Write-Output "Installer contract checks passed for Arem $version."
