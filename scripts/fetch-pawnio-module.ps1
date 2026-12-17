<#
.SYNOPSIS
    Downloads the signed PawnIO SMBus module used by the Glint RAM service.

.DESCRIPTION
    Fetches one pinned release of PawnIO.Modules from GitHub, checks the
    archive's SHA-256, extracts SmbusI801.bin into third_party\pawnio, and
    checks the module against the pin compiled into glint-ramd
    (third_party\pawnio\SmbusI801.bin.sha256). Nothing else is downloaded,
    and Glint itself never uses the network.

    -Pin records the module's hash as the new pin (maintainers only, after
    reviewing a new module release).
#>
[CmdletBinding()]
param([switch]$Pin)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dir = Join-Path $root 'third_party\pawnio'
$module = Join-Path $dir 'SmbusI801.bin'
$pinFile = Join-Path $dir 'SmbusI801.bin.sha256'

$version = '0.2.12'
$url = "https://github.com/namazso/PawnIO.Modules/releases/download/$version/release_$($version -replace '\.', '_').zip"
$zipSha256 = '09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d'

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("glint-pawnio-" + [guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
try {
    $zip = Join-Path $tmp 'modules.zip'
    Write-Host "Downloading PawnIO.Modules $version"
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    $got = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if ($got -ne $zipSha256) { throw "Unexpected archive (SHA-256 $got): aborting." }

    $out = Join-Path $tmp 'x'
    Expand-Archive $zip $out
    $found = @(Get-ChildItem $out -Recurse -Filter 'SmbusI801.bin')
    if ($found.Count -ne 1) { throw "SmbusI801.bin is missing from the archive, or there is more than one." }

    $sha = (Get-FileHash $found[0].FullName -Algorithm SHA256).Hash.ToLower()
    if ($Pin) {
        Set-Content $pinFile $sha -Encoding ascii
        Write-Host "Pinned hash saved: $sha"
    } elseif ($sha -ne (Get-Content $pinFile -Raw).Trim().ToLower()) {
        throw "SmbusI801.bin does not match the pinned hash ($sha): aborting."
    }
    New-Item -ItemType Directory -Force $dir | Out-Null
    Copy-Item $found[0].FullName $module -Force
    Write-Host "Module ready: $module" -ForegroundColor Green
} finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
