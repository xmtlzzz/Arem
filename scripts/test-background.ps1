#Requires -Version 5.1
# Local Windows checks. No desktop clicks, tray instance, live menu or registration.
[CmdletBinding()]
param(
    [switch] $Offline,
    [switch] $Detached,
    [switch] $Package
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if ($Detached) {
    $log = Join-Path ([IO.Path]::GetTempPath()) ('Arem-check-' + [guid]::NewGuid().ToString('N'))
    $options = @('-NoProfile', '-NonInteractive', '-File', ('"' + $PSCommandPath + '"'))
    if ($Offline) { $options += '-Offline' }
    if ($Package) { $options += '-Package' }
    $shell = if ($PSVersionTable.PSEdition -eq 'Core') { 'pwsh.exe' } else { 'powershell.exe' }
    $task = Start-Process -FilePath (Join-Path $PSHOME $shell) -WindowStyle Hidden -PassThru `
        -ArgumentList $options -WorkingDirectory $root -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err"
    return [pscustomobject]@{ Process = $task; Output = "$log.out"; Diagnostics = "$log.err" }
}

function Invoke-CargoCheck {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed ($LASTEXITCODE)" }
}

Push-Location -LiteralPath $root
try {
    $options = @('--locked')
    if ($Offline) { $options += '--offline' }
    Invoke-CargoCheck fmt --all --check
    Invoke-CargoCheck clippy @options --workspace --all-targets --no-deps '--' -D warnings
    Invoke-CargoCheck test @options --workspace --quiet
    Invoke-CargoCheck test @options -p arem-win --example menu_latency
    Invoke-CargoCheck test @options -p arem-win --example native_popup
    # Only run these known hidden tests. Keep each GPUI lifecycle in its own process.
    foreach ($case in @('popup::hidden_tests::cold_hidden_root',
                        'popup::hidden_tests::hidden_root_defers_and_reuses_child',
                        'popup_stress::stress_hidden_menu_frames',
                        'studio::scroll_tests::studio_nested_rule_scrolling')) {
        $lines = Invoke-CargoCheck test @options -p arem-app --bin arem-app '--' --exact $case --ignored --nocapture
        $lines
        if (!($lines -match '^test result: ok\. 1 passed;')) { throw "Missing graphics test: $case" }
    }
    & (Join-Path $PSScriptRoot 'test-portable-update.ps1')
    if ($Package) { & (Join-Path $PSScriptRoot 'package-windows.ps1') -Offline:$Offline }
    Write-Output 'Arem background checks passed.'
} finally {
    Pop-Location
}
