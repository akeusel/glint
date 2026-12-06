<#
.SYNOPSIS
    Builds Glint-Setup.exe, the one file a user downloads to install Glint.

.DESCRIPTION
    1. Builds glint.exe, uninstall.exe and glint-ramd.exe (release).
    2. Fetches the pinned PawnIO module if it is missing.
    3. Builds the installer with those files compressed inside it.
    4. Writes dist\Glint-Setup-<version>.exe and its SHA-256.

    Needs Rust (MSVC) and the Visual Studio Build Tools, as described in the
    README. The result runs on any Windows 10/11 x64 PC, with nothing else
    installed.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$release = Join-Path $root 'target\release'
$dist = Join-Path $root 'dist'

function Step($text) { Write-Host "==> $text" -ForegroundColor Cyan }
function Invoke-Cargo { & cargo.exe @args; if ($LASTEXITCODE) { throw "cargo $args failed" } }

Push-Location $root
try {
    Step 'Building Glint, its uninstaller and the RAM service'
    Invoke-Cargo build --release --locked -p glint -p glint-uninstall -p glint-ramd

    if (-not (Test-Path 'third_party\pawnio\SmbusI801.bin')) {
        Step 'Fetching the PawnIO module'
        & (Join-Path $PSScriptRoot 'fetch-pawnio-module.ps1')
    }
    $pin = (Get-Content 'third_party\pawnio\SmbusI801.bin.sha256' -Raw).Trim().ToLower()
    if ((Get-FileHash 'third_party\pawnio\SmbusI801.bin' -Algorithm SHA256).Hash.ToLower() -ne $pin) {
        throw 'SmbusI801.bin does not match its pinned SHA-256.'
    }

    Step 'Building the installer'
    $env:GLINT_PAYLOAD_DIR = $release
    try { Invoke-Cargo build --release --locked -p glint-setup }
    finally { Remove-Item Env:GLINT_PAYLOAD_DIR }

    $version = [regex]::Match((Get-Content -Raw 'Cargo.toml'), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
    New-Item -ItemType Directory -Force $dist | Out-Null
    $out = Join-Path $dist "Glint-Setup-$version.exe"
    Copy-Item (Join-Path $release 'glint-setup.exe') $out -Force
    $hash = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
    Set-Content "$out.sha256" "$hash  Glint-Setup-$version.exe" -Encoding ascii

    $mb = '{0:N1}' -f ((Get-Item $out).Length / 1MB)
    Write-Host "Glint-Setup-$version.exe ($mb MB)" -ForegroundColor Green
    Write-Host "SHA-256 $hash"
} finally {
    Pop-Location
}
