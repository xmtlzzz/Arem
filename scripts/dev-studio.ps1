#Requires -Version 5.1
# Build the three Arem binaries into a shared external target directory and
# launch Studio. Useful when the repository lives in a sandboxed / Low-IL
# folder where an in-tree target directory is awkward.
[CmdletBinding()]
param(
    [string] $TargetDir = '',
    [ValidateSet('debug', 'release', 'dist')][string] $Profile = 'debug',
    [switch] $BuildOnly,
    [switch] $PreviewPopup,
    [switch] $NoHook,
    [switch] $Offline
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
try {
    if (-not [string]::IsNullOrWhiteSpace($TargetDir)) {
        $resolvedTargetDir = $TargetDir.Trim()
    } elseif (-not [string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        $resolvedTargetDir = $env:CARGO_TARGET_DIR.Trim()
    } elseif (Test-Path -LiteralPath 'D:\' -PathType Container) {
        $resolvedTargetDir = 'D:\build-cache\arem-target'
    } else {
        $resolvedTargetDir = Join-Path $env:LOCALAPPDATA 'Arem-build\target'
    }
    $resolvedTargetDir = [IO.Path]::GetFullPath($resolvedTargetDir)
    $env:CARGO_TARGET_DIR = $resolvedTargetDir

    $cargoArgs = @('build', '--locked')
    if ($Offline) { $cargoArgs += '--offline' }
    if ($Profile -ne 'debug') { $cargoArgs += @('--profile', $Profile) }
    $packages = @('arem-app', 'arem-runtime')
    if (-not $NoHook) { $packages += 'arem-hook' }
    foreach ($package in $packages) {
        $cargoArgs += @('-p', $package)
    }

    Write-Host "Target dir: $resolvedTargetDir"
    Write-Host "Building: $($packages -join ', ')"
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $appExe = Join-Path $resolvedTargetDir (Join-Path $Profile 'arem-app.exe')
    if (-not (Test-Path -LiteralPath $appExe -PathType Leaf)) {
        throw "Built binary not found: $appExe"
    }

    $aclOutput = (& icacls $appExe) -join "`n"
    if ($aclOutput -match 'Low Mandatory Level') {
        $warning = ("{0} still has Low Mandatory Level. If another process " +
            "cannot launch or read it, move the target directory to a " +
            "normal-permission location or build outside the sandbox.") -f $appExe
        Write-Warning $warning
    }

    Write-Host "Output: $appExe"
    if ($BuildOnly) {
        return
    }

    if ($PreviewPopup) {
        Write-Host "Launching: $appExe --preview-popup"
        Start-Process -FilePath $appExe -ArgumentList '--preview-popup'
    } else {
        Write-Host "Launching: $appExe"
        Start-Process -FilePath $appExe
    }
} finally {
    Pop-Location
}
