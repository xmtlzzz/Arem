#Requires -Version 5.1
# Alternate the two font paths in a single test binary. Each sample starts a
# fresh process, creates one hidden popup and exits without touching the tray.
[CmdletBinding()]
param(
    [ValidateRange(1, 100)][int] $Pairs = 10,
    [ValidateSet('test', 'dist')][string] $Profile = 'test',
    [switch] $Offline
)

$ErrorActionPreference = 'Stop'
$savedSerial = $env:AREM_TEST_SERIAL_FONTS
$savedIsolated = $env:AREM_TEST_ISOLATED_FRAMES
Push-Location -LiteralPath (Join-Path $PSScriptRoot '..')
try {
    $options = @('--locked', '--profile', $Profile, '--no-run', '--message-format=json-render-diagnostics')
    if ($Offline) { $options += '--offline' }
    $binary = cargo test -p arem-app --bin arem-app @options |
        Where-Object { $_ -match '"executable":"[^"]+' } |
        ForEach-Object { ConvertFrom-Json -InputObject $_ } |
        Where-Object { $_.target.name -eq 'arem-app' -and $_.profile.test } |
        Select-Object -ExpandProperty executable
    if ($LASTEXITCODE -ne 0 -or @($binary).Count -ne 1 -or !(Test-Path -LiteralPath $binary -PathType Leaf)) {
        throw 'Could not find the test executable'
    }
    $env:AREM_TEST_ISOLATED_FRAMES = '1'
    for ($i = 0; $i -lt $Pairs; $i++) {
        foreach ($j in 0, 1) {
            $serial = ($i + $j) % 2 -eq 0
            $env:AREM_TEST_SERIAL_FONTS = if ($serial) { '1' } else { $null }
            $lines = & $binary --ignored --exact popup::hidden_tests::cold_hidden_root --nocapture
            $sample = @($lines -match '^cold_root_us ')
            if ($LASTEXITCODE -ne 0 -or $sample.Count -ne 1) {
                throw "Cold start measurement failed at pair $($i + 1): $lines"
            }
            $row = [ordered]@{
                pair = $i + 1
                mode = if ($serial) { 'serial' } else { 'parallel' }
            }
            foreach ($item in ($sample[0] -split ' ' | Select-Object -Skip 1)) {
                $name, $value = $item -split '='
                $row[$name] = [long]$value
            }
            [pscustomobject]$row
        }
    }
} finally {
    $env:AREM_TEST_SERIAL_FONTS = $savedSerial
    $env:AREM_TEST_ISOLATED_FRAMES = $savedIsolated
    Pop-Location
}
