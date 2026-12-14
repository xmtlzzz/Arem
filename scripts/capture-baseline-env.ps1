#Requires -Version 5.1
# Read-only baseline environment & binary hash collector for Roadmap A-01 / A-02.
# Never clicks the desktop, never restarts Explorer, and never edits the registry.
[CmdletBinding()]
param(
    [string] $BuildDir = '',
    [string] $OutJson = '',
    [string] $OutMarkdown = '',
    [string] $BackupRegistryDir = ''
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

function Mask-Path([string] $Path) {
    if (-not $Path) { return '' }
    $masked = $Path
    if ($env:USERPROFILE) {
        $masked = $masked.Replace($env:USERPROFILE, '%USERPROFILE%')
        $masked = $masked.Replace($env:USERPROFILE.ToLowerInvariant(), '%USERPROFILE%')
    }
    if ($env:USERNAME) {
        $masked = $masked -replace ([regex]::Escape($env:USERNAME)), '<USER>'
    }
    return $masked
}

function Get-FileManifest([string] $Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $null
    }
    $item = Get-Item -LiteralPath $Path
    $hash = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    $ver = $item.VersionInfo
    [ordered]@{
        path = Mask-Path $item.FullName
        size_bytes = $item.Length
        sha256 = $hash
        file_version = if ($ver.FileVersion) { $ver.FileVersion.Trim() } else { '' }
        product_version = if ($ver.ProductVersion) { $ver.ProductVersion.Trim() } else { '' }
        last_write_utc = $item.LastWriteTimeUtc.ToString('o')
    }
}

function Resolve-BuildDir([string] $Explicit) {
    if ($Explicit -and (Test-Path -LiteralPath $Explicit -PathType Container)) {
        return (Resolve-Path -LiteralPath $Explicit).Path
    }
    foreach ($rel in @('target\dist', 'target\release', 'target\debug')) {
        $cand = Join-Path $root $rel
        if (Test-Path -LiteralPath (Join-Path $cand 'arem-app.exe')) {
            return $cand
        }
    }
    return ''
}

$gitCommit = (& git -C $root rev-parse --short HEAD 2>$null).Trim()
$gitBranch = (& git -C $root branch --show-current 2>$null).Trim()
$resolvedBuildDir = Resolve-BuildDir $BuildDir

# Running Arem process & Explorer loaded modules (read-only)
$runningArem = @()
foreach ($proc in (Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue)) {
    $exePath = ''
    try { $exePath = $proc.MainModule.FileName } catch {}
    $runningArem += [ordered]@{
        pid = $proc.Id
        path = Mask-Path $exePath
        private_kib = [math]::Round($proc.PrivateMemorySize64 / 1024, 1)
        handles = $proc.HandleCount
        binary = if ($exePath) { Get-FileManifest $exePath } else { $null }
    }
}

$explorerModules = @()
foreach ($proc in (Get-Process -Name 'explorer' -ErrorAction SilentlyContinue)) {
    $matched = @()
    try {
        foreach ($mod in $proc.Modules) {
            if ($mod.ModuleName -match '^(arem_hook|shell)\.dll$' -or $mod.FileName -match 'Nilesoft|Arem') {
                $matched += [ordered]@{
                    name = $mod.ModuleName
                    path = Mask-Path $mod.FileName
                }
            }
        }
    } catch {}
    $explorerModules += [ordered]@{
        pid = $proc.Id
        private_kib = [math]::Round($proc.PrivateMemorySize64 / 1024, 1)
        handles = $proc.HandleCount
        hook_modules = $matched
    }
}

# Candidate Nilesoft Shell files (read-only)
$nilesoftFiles = @()
foreach ($candidate in @(
    (Join-Path $env:ProgramFiles 'Nilesoft Shell\shell.dll'),
    (Join-Path $env:ProgramFiles 'Nilesoft Shell\shell.exe')
)) {
    $m = Get-FileManifest $candidate
    if ($m) { $nilesoftFiles += $m }
}

# ContextMenuHandlers & Win11 Classic Menu summary (read-only, LiteralPath safe for `*`)
$regScopes = @(
    'HKCU:\Software\Classes\*\shellex\ContextMenuHandlers',
    'HKCU:\Software\Classes\Directory\shellex\ContextMenuHandlers',
    'HKCU:\Software\Classes\Directory\Background\shellex\ContextMenuHandlers',
    'HKCU:\Software\Classes\Folder\shellex\ContextMenuHandlers'
)
$handlers = [ordered]@{}
foreach ($scope in $regScopes) {
    $names = @()
    if (Test-Path -LiteralPath $scope) {
        $names = @(Get-ChildItem -LiteralPath $scope -ErrorAction SilentlyContinue | ForEach-Object { $_.PSChildName } | Sort-Object)
    }
    $handlers[$scope] = $names
}
$classicKey = 'HKCU:\Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32'
$classicEnabled = Test-Path -LiteralPath $classicKey

# Anonymized hardware & OS metadata
$os = Get-CimInstance Win32_OperatingSystem
$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object {
    [ordered]@{
        name = $_.Name
        driver_version = $_.DriverVersion
        driver_date = if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') } else { '' }
    }
})

Add-Type -AssemblyName System.Windows.Forms
try {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class BaselineDpi {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
}
"@ -ErrorAction SilentlyContinue
} catch {}
$systemDpi = 96
try {
    [BaselineDpi]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
    $systemDpi = [BaselineDpi]::GetDpiForSystem()
} catch {}
$screens = @([System.Windows.Forms.Screen]::AllScreens | ForEach-Object {
    [ordered]@{
        primary = $_.Primary
        bounds = "$($_.Bounds.Width)x$($_.Bounds.Height)"
        work_area = "$($_.WorkingArea.Width)x$($_.WorkingArea.Height)"
        bits_per_pixel = $_.BitsPerPixel
    }
})

# Anonymized local config summary (counts and mode flags only, zero titles/paths)
$configSummary = $null
$configPath = Join-Path $env:APPDATA 'Arem\config.toml'
if (Test-Path -LiteralPath $configPath) {
    $raw = Get-Content -LiteralPath $configPath -Raw -Encoding UTF8
    $configSummary = [ordered]@{
        path = Mask-Path $configPath
        size_bytes = (Get-Item -LiteralPath $configPath).Length
        item_blocks = ([regex]::Matches($raw, '(?m)^\[\[items\]\]')).Count
        native_rule_blocks = ([regex]::Matches($raw, '(?m)^\[\[native_rules\]\]')).Count
        quick_action_blocks = ([regex]::Matches($raw, '(?m)^\[\[quick_actions\]\]')).Count
        import_blocks = ([regex]::Matches($raw, '(?m)^\[\[imports\]\]')).Count
    }
}

# Optional registry backup before A-02 extension switching
$backupFiles = @()
if ($BackupRegistryDir) {
    New-Item -ItemType Directory -Path $BackupRegistryDir -Force | Out-Null
    $exports = @(
        @{ name = 'hkcu-classic-menu.reg'; key = 'HKCU\Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}'; ps = 'HKCU:\Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}' },
        @{ name = 'hkcu-arem-clsid.reg'; key = 'HKCU\Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'; ps = 'HKCU:\Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}' },
        @{ name = 'hkcu-nilesoft-clsid.reg'; key = 'HKCU\Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'; ps = 'HKCU:\Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}' },
        @{ name = 'hkcu-star-handlers.reg'; key = 'HKCU\Software\Classes\*\shellex\ContextMenuHandlers'; ps = 'HKCU:\Software\Classes\*\shellex\ContextMenuHandlers' },
        @{ name = 'hkcu-dir-handlers.reg'; key = 'HKCU\Software\Classes\Directory\shellex\ContextMenuHandlers'; ps = 'HKCU:\Software\Classes\Directory\shellex\ContextMenuHandlers' },
        @{ name = 'hkcu-bg-handlers.reg'; key = 'HKCU\Software\Classes\Directory\Background\shellex\ContextMenuHandlers'; ps = 'HKCU:\Software\Classes\Directory\Background\shellex\ContextMenuHandlers' },
        @{ name = 'hkcu-drive-handlers.reg'; key = 'HKCU\Software\Classes\Drive\shellex\ContextMenuHandlers'; ps = 'HKCU:\Software\Classes\Drive\shellex\ContextMenuHandlers' },
        @{ name = 'hkcu-desktopbg-handlers.reg'; key = 'HKCU\Software\Classes\DesktopBackground\shellex\ContextMenuHandlers'; ps = 'HKCU:\Software\Classes\DesktopBackground\shellex\ContextMenuHandlers' },
        @{ name = 'hkcu-folder-handlers.reg'; key = 'HKCU\Software\Classes\Folder\shellex\ContextMenuHandlers'; ps = 'HKCU:\Software\Classes\Folder\shellex\ContextMenuHandlers' }
    )
    $backupMeta = @()
    foreach ($exp in $exports) {
        $existed = Test-Path -LiteralPath $exp.ps
        $dest = Join-Path $BackupRegistryDir $exp.name
        $exported = $false
        if ($existed) {
            $rp = Start-Process -FilePath 'reg.exe' -ArgumentList @('export', $exp.key, $dest, '/y') -WindowStyle Hidden -Wait -PassThru
            if ($rp.ExitCode -eq 0 -and (Test-Path -LiteralPath $dest)) {
                $exported = $true
                $backupFiles += (Mask-Path $dest)
            }
        }
        $backupMeta += [ordered]@{
            name = $exp.name
            key = $exp.key
            existed = $existed
            exported = $exported
        }
    }
    $metaJson = $backupMeta | ConvertTo-Json -Depth 4
    [IO.File]::WriteAllText((Join-Path $BackupRegistryDir 'backup-manifest.json'), $metaJson + "`n", [Text.UTF8Encoding]::new($false))
}

$manifest = [ordered]@{
    captured_utc = [DateTime]::UtcNow.ToString('o')
    git = [ordered]@{
        commit = $gitCommit
        branch = $gitBranch
    }
    os = [ordered]@{
        caption = $os.Caption.Trim()
        version = $os.Version
        build_number = $os.BuildNumber
        architecture = $os.OSArchitecture
    }
    display = [ordered]@{
        system_dpi = $systemDpi
        scale_percent = [math]::Round($systemDpi * 100.0 / 96.0)
        screens = $screens
    }
    gpus = $gpus
    build_artifacts = [ordered]@{
        directory = Mask-Path $resolvedBuildDir
        arem_app = if ($resolvedBuildDir) { Get-FileManifest (Join-Path $resolvedBuildDir 'arem-app.exe') } else { $null }
        arem_hook = if ($resolvedBuildDir) { Get-FileManifest (Join-Path $resolvedBuildDir 'arem_hook.dll') } else { $null }
    }
    nilesoft_artifacts = $nilesoftFiles
    running_arem = $runningArem
    explorer_processes = $explorerModules
    hkcu_handlers = $handlers
    win11_classic_menu_hkcu = $classicEnabled
    local_config_summary = $configSummary
    registry_backups = $backupFiles
}

$json = $manifest | ConvertTo-Json -Depth 8
if ($OutJson) {
    $parent = Split-Path -Parent $OutJson
    if ($parent) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
    [IO.File]::WriteAllText($OutJson, $json + "`n", [Text.UTF8Encoding]::new($false))
}

if ($OutMarkdown) {
    $parent = Split-Path -Parent $OutMarkdown
    if ($parent) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add('# A-01 Anonymized Baseline Environment Manifest')
    $lines.Add('')
    $lines.Add("- Captured (UTC): ``$($manifest.captured_utc)``")
    $lines.Add("- Git: ``$($manifest.git.commit)`` (branch ``$($manifest.git.branch)``)")
    $lines.Add("- OS: $($manifest.os.caption) (Version ``$($manifest.os.version)``, Build ``$($manifest.os.build_number)``, $($manifest.os.architecture))")
    $lines.Add("- System DPI: ``$($manifest.display.system_dpi)`` (``$($manifest.display.scale_percent)%``)")
    $lines.Add("- Win11 Classic Menu HKCU key present: ``$($manifest.win11_classic_menu_hkcu)``")
    $lines.Add('')
    $lines.Add('## Displays & GPUs')
    $lines.Add('')
    foreach ($s in $screens) {
        $lines.Add("- Screen (primary=$($s.primary)): bounds ``$($s.bounds)``, work_area ``$($s.work_area)``")
    }
    foreach ($g in $gpus) {
        $lines.Add("- GPU: $($g.name) — driver ``$($g.driver_version)`` ($($g.driver_date))")
    }
    $lines.Add('')
    $lines.Add('## Binary Hashes (SHA-256)')
    $lines.Add('')
    $lines.Add('| Artifact | Path | Size (bytes) | SHA-256 |')
    $lines.Add('| :--- | :--- | ---: | :--- |')
    if ($manifest.build_artifacts.arem_app) {
        $b = $manifest.build_artifacts.arem_app
        $lines.Add("| Build arem-app.exe | ``$($b.path)`` | $($b.size_bytes) | ``$($b.sha256)`` |")
    }
    if ($manifest.build_artifacts.arem_hook) {
        $b = $manifest.build_artifacts.arem_hook
        $lines.Add("| Build arem_hook.dll | ``$($b.path)`` | $($b.size_bytes) | ``$($b.sha256)`` |")
    }
    foreach ($r in $runningArem) {
        if ($r.binary) {
            $b = $r.binary
            $lines.Add("| Running arem-app.exe (PID $($r.pid)) | ``$($b.path)`` | $($b.size_bytes) | ``$($b.sha256)`` |")
        }
    }
    foreach ($n in $nilesoftFiles) {
        $lines.Add("| Nilesoft | ``$($n.path)`` | $($n.size_bytes) | ``$($n.sha256)`` |")
    }
    $lines.Add('')
    $lines.Add('## Explorer Loaded Hook Modules & HKCU Handlers')
    $lines.Add('')
    foreach ($e in $explorerModules) {
        $mods = if ($e.hook_modules.Count -gt 0) {
            ($e.hook_modules | ForEach-Object { "$($_.name) ($($_.path))" }) -join '; '
        } else {
            'none detected'
        }
        $lines.Add("- explorer.exe (PID $($e.pid), private=$($e.private_kib) KiB, handles=$($e.handles)): ``$mods``")
    }
    foreach ($k in $handlers.Keys) {
        $vals = if ($handlers[$k].Count -gt 0) { $handlers[$k] -join ', ' } else { '(none)' }
        $lines.Add("- ``$k``: ``$vals``")
    }
    if ($configSummary) {
        $lines.Add('')
        $lines.Add('## Local Config Summary (Anonymized)')
        $lines.Add('')
        $lines.Add("- Path: ``$($configSummary.path)`` ($($configSummary.size_bytes) bytes)")
        $lines.Add("- Counts: ``items=$($configSummary.item_blocks)``, ``native_rules=$($configSummary.native_rule_blocks)``, ``quick_actions=$($configSummary.quick_action_blocks)``, ``imports=$($configSummary.import_blocks)``")
    }
    [IO.File]::WriteAllText($OutMarkdown, ($lines -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
}

Write-Output $json
