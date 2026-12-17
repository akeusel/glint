<#
.SYNOPSIS
    Builds Glint from source and installs it on this PC.

.DESCRIPTION
    Builds Glint-Setup.exe with build-release.ps1, then runs it: the installer
    window by default, or a silent install or update with -Silent. Settings in
    %APPDATA%\Glint are kept.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\install.ps1
    powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -Silent
#>
[CmdletBinding()]
param([switch]$Silent)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

& (Join-Path $PSScriptRoot 'build-release.ps1')

$version = [regex]::Match((Get-Content -Raw (Join-Path $root 'Cargo.toml')), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
$setup = Join-Path $root "dist\Glint-Setup-$version.exe"
$arguments = if ($Silent) { @('--silent') } else { @() }

# WaitForExit, not -Wait: -Wait would also wait for the Glint it starts.
$p = Start-Process $setup -ArgumentList $arguments -PassThru
$p.WaitForExit()
if ($p.ExitCode) { throw "Glint-Setup.exe ended with code $($p.ExitCode) (see %TEMP%\Glint-Setup.log)." }
