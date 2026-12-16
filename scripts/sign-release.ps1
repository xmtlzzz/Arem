#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Directory,
    [Parameter(Mandatory)] [string] $Version,
    [switch] $VerifyOnly
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
try { Add-Type -AssemblyName System.Security.Cryptography.Cng -ErrorAction Stop } catch { }
$keyName = 'Arem.Update.P256.v1'
$publicKeyPath = Join-Path (Split-Path $PSScriptRoot -Parent) 'assets\update-p256.pub'

function Assert-RegularFile([string] $Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item -isnot [IO.FileInfo] -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular file: $Path"
    }
}

function Read-PackageHash([string] $Path, [string] $Name) {
    Assert-RegularFile $Path
    $sidecar = "$Path.sha256"
    if (!(Test-Path -LiteralPath $sidecar -PathType Leaf)) { throw "Missing checksum file: $sidecar" }
    Assert-RegularFile $sidecar
    $line = [IO.File]::ReadAllText($sidecar).Trim()
    if ($line -cnotmatch '^([0-9A-Fa-f]{64})  (.+)$') {
        throw "Malformed checksum file: $sidecar"
    }
    if ($Matches[2] -cne $Name) { throw "Checksum file names the wrong file: $sidecar" }
    $expected = $Matches[1].ToLowerInvariant()
    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -cne $expected) { throw "SHA256 mismatch: $Path" }
    return $actual
}

function Assert-ZipVersion([string] $Path, [string] $Expected) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $stream = [IO.File]::OpenRead($Path)
    try {
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            $entries = @($zip.Entries | Where-Object { $_.FullName -ceq 'AREM-VERSION.txt' })
            if ($entries.Count -ne 1 -or [string]::IsNullOrEmpty($entries[0].Name) -or
                $entries[0].Length -gt 64) {
                throw "ZIP is missing a valid AREM-VERSION.txt: $Path"
            }
            $reader = [IO.StreamReader]::new($entries[0].Open(), [Text.Encoding]::ASCII, $true)
            try { $actual = $reader.ReadToEnd().Trim() } finally { $reader.Dispose() }
            if ($actual -cne $Expected) {
                throw "ZIP version '$actual' does not match '$Expected'"
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
}

function Test-PackageSignature([byte[]] $PublicKey, [byte[]] $Message, [byte[]] $Signature) {
    if ($PublicKey.Length -ne 72 -or $Signature.Length -ne 64) { return $false }
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $hash = $sha.ComputeHash($Message) } finally { $sha.Dispose() }
        $pub = $null
        $ecdsa = $null
        try {
            $pub = [Security.Cryptography.CngKey]::Import(
                $PublicKey,
                [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
            $ecdsa = [Security.Cryptography.ECDsaCng]::new($pub)
            return $ecdsa.VerifyHash($hash, $Signature)
        } finally {
            if ($ecdsa) { $ecdsa.Dispose() }
            if ($pub) { $pub.Dispose() }
        }
    } catch {
        return $false
    }
}

function Assert-ExistingSignature(
    [string] $PackagePath,
    [string] $Name,
    [string] $Hash,
    [byte[]] $PublicKey
) {
    $signaturePath = "$PackagePath.sha256.sig"
    if (!(Test-Path -LiteralPath $signaturePath -PathType Leaf)) {
        throw "Missing signature: $signaturePath"
    }
    Assert-RegularFile $signaturePath
    $signature = [IO.File]::ReadAllBytes($signaturePath)
    if ($signature.Length -ne 64) { throw "Invalid signature length: $signaturePath" }
    $message = [Text.Encoding]::ASCII.GetBytes("$Hash  $Name")
    if (!(Test-PackageSignature $PublicKey $message $signature)) {
        throw "Invalid signature: $signaturePath"
    }
}

if ($Version -cnotmatch '^\d+\.\d+\.\d+$') {
    throw "Version must have three numeric parts: $Version"
}
$directoryItem = Get-Item -LiteralPath $Directory
if ($directoryItem -isnot [IO.DirectoryInfo] -or
    ($directoryItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw "Select a regular release directory: $Directory"
}
$folder = $directoryItem.FullName.TrimEnd('\')
$zipName = "Arem-$Version-windows-x64.zip"
$setupName = "Arem-$Version-windows-x64-setup.exe"
$packages = @(
    [pscustomobject]@{ Path = (Join-Path $folder $zipName); Name = $zipName; Hash = $null; Zip = $true }
    [pscustomobject]@{ Path = (Join-Path $folder $setupName); Name = $setupName; Hash = $null; Zip = $false }
)

$publicKey = [IO.File]::ReadAllBytes($publicKeyPath)
if ($publicKey.Length -ne 72) { throw "Invalid update public key: $publicKeyPath" }
foreach ($package in $packages) {
    $package.Hash = Read-PackageHash $package.Path $package.Name
    if ($package.Zip) { Assert-ZipVersion $package.Path $Version }
}

if ($VerifyOnly) {
    foreach ($package in $packages) {
        Assert-ExistingSignature $package.Path $package.Name $package.Hash $publicKey
        [pscustomobject]@{
            Package = $package.Path
            Signature = "$($package.Path).sha256.sig"
            Verified = $true
        }
    }
    return
}

foreach ($package in $packages) {
    $signaturePath = "$($package.Path).sha256.sig"
    if (Test-Path -LiteralPath $signaturePath) {
        throw "Signature already exists; refusing to overwrite: $signaturePath"
    }
}

$key = $null
$ecdsa = $null
try {
    try {
        $key = [Security.Cryptography.CngKey]::Open(
            $keyName,
            [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider,
            [Security.Cryptography.CngKeyOpenOptions]::UserKey)
    } catch {
        throw "Cannot open the current-user CNG key '$keyName': $($_.Exception.Message)"
    }
    $exportedKey = $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
    if ([Convert]::ToBase64String($exportedKey) -cne [Convert]::ToBase64String($publicKey)) {
        throw "The CNG key '$keyName' does not match $publicKeyPath"
    }
    $ecdsa = [Security.Cryptography.ECDsaCng]::new($key)
    $pending = @()
    foreach ($package in $packages) {
        $message = [Text.Encoding]::ASCII.GetBytes("$($package.Hash)  $($package.Name)")
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $hash = $sha.ComputeHash($message) } finally { $sha.Dispose() }
        $signature = $ecdsa.SignHash($hash)
        if ($signature.Length -ne 64 -or
            !(Test-PackageSignature $publicKey $message $signature)) {
            throw "Generated signature is not a valid 64-byte P1363 signature: $($package.Path)"
        }
        $pending += [pscustomobject]@{
            Package = $package.Path
            Signature = "$($package.Path).sha256.sig"
            Bytes = $signature
        }
    }
    $created = @()
    try {
        foreach ($item in $pending) {
            $stream = [IO.File]::Open(
                $item.Signature,
                [IO.FileMode]::CreateNew,
                [IO.FileAccess]::Write,
                [IO.FileShare]::None)
            $created += $item.Signature
            try { $stream.Write($item.Bytes, 0, $item.Bytes.Length) } finally { $stream.Dispose() }
        }
    } catch {
        foreach ($path in $created) {
            try { [IO.File]::Delete($path) } catch { }
        }
        throw
    }
    $pending | Select-Object Package, Signature
} finally {
    if ($ecdsa) { $ecdsa.Dispose() }
    if ($key) { $key.Dispose() }
}
