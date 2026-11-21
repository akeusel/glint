<#
.SYNOPSIS
    Installs, updates or removes the Glint RAM service (administrator).

.DESCRIPTION
    RAM lighting goes through the SMBus, which only an administrator can reach.
    This script installs glint-ramd, a small Windows service that owns the bus,
    while Glint itself keeps running without privileges.

    - Requires the PawnIO driver (winget install --id namazso.PawnIO -e).
    - Installs to "C:\Program Files\Glint" (writable by administrators only:
      a service must never run from a folder a normal user can modify).
    - Checks the PawnIO module against the pinned SHA-256.
    - Quoted service path, restart on failure, minimal privileges.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\ram-service.ps1
    powershell -ExecutionPolicy Bypass -File scripts\ram-service.ps1 -Uninstall
#>
[CmdletBinding()]
param([switch]$Uninstall, [string]$Source)

$ErrorActionPreference = 'Stop'
$name = 'GlintRam'
$dest = Join-Path $env:ProgramFiles 'Glint'
$exe = Join-Path $dest 'glint-ramd.exe'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    $argv = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"")
    if ($Uninstall) { $argv += '-Uninstall' }
    if ($Source) { $argv += @('-Source', "`"$Source`"") }
    $p = Start-Process powershell.exe -Verb RunAs -ArgumentList $argv -Wait -PassThru
    exit $p.ExitCode
}

function Step($text) { Write-Host "==> $text" -ForegroundColor Cyan }

function Remove-RamService {
    if (Get-Service $name -ErrorAction SilentlyContinue) {
        Step 'Stopping the RAM service'
        Stop-Service $name -Force -ErrorAction SilentlyContinue
        (Get-Service $name).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(10))
        sc.exe delete $name | Out-Null
    }
}

try {
    if ($Uninstall) {
        Remove-RamService
        Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
        Write-Host 'RAM service uninstalled.' -ForegroundColor Green
        exit 0
    }

    if (-not $Source) { $Source = Split-Path -Parent $PSScriptRoot }
    $built = Join-Path $Source 'target\release\glint-ramd.exe'
    $module = Join-Path $Source 'third_party\pawnio\SmbusI801.bin'
    $pin = (Get-Content (Join-Path $Source 'third_party\pawnio\SmbusI801.bin.sha256') -Raw).Trim().ToLower()

    if (-not (Get-Service PawnIO -ErrorAction SilentlyContinue)) {
        throw "The PawnIO driver is not installed. Run: winget install --id namazso.PawnIO -e"
    }
    if (-not (Test-Path $built)) { throw "Executable not found: $built (run scripts\install.ps1)" }
    if (-not (Test-Path $module)) { throw "Module introuvable : $module (lancez scripts\fetch-pawnio-module.ps1)" }
    if ((Get-FileHash $module -Algorithm SHA256).Hash.ToLower() -ne $pin) { throw 'SmbusI801.bin : empreinte inattendue.' }

    Remove-RamService

    Step "Installing to $dest"
    New-Item -ItemType Directory -Force $dest | Out-Null
    Copy-Item $built $exe -Force
    Copy-Item $module (Join-Path $dest 'SmbusI801.bin') -Force

    Step 'Creating the service'
    # Quoted path: a path with spaces must never be ambiguous for the SCM.
    New-Service -Name $name -BinaryPathName "`"$exe`"" -DisplayName 'Glint RAM' -StartupType Automatic `
        -Description 'RAM lighting for Glint. The only privileged part of Glint; no network access.' | Out-Null
    sc.exe failure $name reset= 86400 actions= restart/5000/restart/30000// | Out-Null
    # Drop every privilege the service does not need.
    sc.exe privs $name SeChangeNotifyPrivilege/SeCreateGlobalPrivilege | Out-Null
    sc.exe sidtype $name unrestricted | Out-Null

    Step 'Starting the service'
    Start-Service $name
    Write-Host 'RAM service installed.' -ForegroundColor Green
    exit 0
} catch {
    Write-Host "Erreur : $_" -ForegroundColor Red
    Read-Host 'Press Enter to close' | Out-Null # the elevated window would vanish otherwise
    exit 1
}
