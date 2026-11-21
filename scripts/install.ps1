<#
.SYNOPSIS
    Builds and installs (or updates) Glint for the current user.

.DESCRIPTION
    - Builds the release exe (skip with -NoBuild).
    - Closes the running Glint cleanly, replaces the exe, restarts it.
    - Installs to %LOCALAPPDATA%\Programs\Glint (per-user, no admin rights).
    - Creates the Start-menu shortcut and the "Apps > Installed apps" entry.
    - Keeps the user's settings (%APPDATA%\Glint) and the autostart choice.
    - -WithRam also installs the RAM lighting service (one admin prompt); an
      already installed RAM service is updated automatically.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\install.ps1
    powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -WithRam
#>
[CmdletBinding()]
param([switch]$NoBuild, [switch]$WithRam)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\Glint'
$exe = Join-Path $dest 'glint.exe'
$built = Join-Path $root 'target\release\glint.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Glint.lnk'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glint'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

function Step($text) { Write-Host "==> $text" -ForegroundColor Cyan }

if (-not $NoBuild) {
    Step 'Compilation (release)'
    Push-Location $root
    try { cargo build --release --locked; if ($LASTEXITCODE) { throw 'cargo build a échoué' } }
    finally { Pop-Location }
}
if (-not (Test-Path $built)) { throw "Exécutable introuvable : $built" }

Step 'Fermeture de Glint'
if (Test-Path $exe) { & $exe quit | Out-Null }
# Older builds don't understand `quit`: fall back to stopping the process.
Get-Process glint -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } |
    ForEach-Object { $_ | Stop-Process -Force; $_.WaitForExit(5000) | Out-Null }

Step "Installation dans $dest"
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $built $exe -Force
Copy-Item (Join-Path $root 'assets\glint.ico') $dest -Force
Copy-Item (Join-Path $PSScriptRoot 'uninstall.ps1') $dest -Force
Copy-Item (Join-Path $PSScriptRoot 'ram-service.ps1') $dest -Force
$version = [regex]::Match((Get-Content -Raw (Join-Path $root 'Cargo.toml')), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value

Step 'Raccourci du menu Démarrer'
$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut($shortcut)
$lnk.TargetPath = $exe
$lnk.Arguments = 'settings'
$lnk.WorkingDirectory = $dest
$lnk.IconLocation = (Join-Path $dest 'glint.ico')
$lnk.Description = 'Glint – contrôle RGB ultra-léger'
$lnk.Save()

Step 'Entrée « Applications installées »'
New-Item -Force $uninstallKey | Out-Null
$size = [int]((Get-ChildItem $dest | Measure-Object Length -Sum).Sum / 1KB)
$props = @{
    DisplayName          = 'Glint'
    DisplayVersion       = $version
    Publisher            = 'Glint'
    DisplayIcon          = (Join-Path $dest 'glint.ico')
    InstallLocation      = $dest
    UninstallString      = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$dest\uninstall.ps1`""
    QuietUninstallString = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$dest\uninstall.ps1`" -Quiet"
}
foreach ($k in $props.Keys) { Set-ItemProperty $uninstallKey $k $props[$k] }
Set-ItemProperty $uninstallKey EstimatedSize $size -Type DWord
Set-ItemProperty $uninstallKey NoModify 1 -Type DWord
Set-ItemProperty $uninstallKey NoRepair 1 -Type DWord

# Keep "start with Windows" pointing at the installed exe if it was enabled.
$run = (Get-ItemProperty $runKey -ErrorAction SilentlyContinue).Glint
if ($run -and $run -ne "`"$exe`"") { Set-ItemProperty $runKey Glint "`"$exe`"" }

if ($WithRam -or (Get-Service GlintRam -ErrorAction SilentlyContinue)) {
    Step 'Service RAM (demande les droits administrateur)'
    if (-not (Test-Path (Join-Path $root 'third_party\pawnio\SmbusI801.bin'))) {
        & (Join-Path $PSScriptRoot 'fetch-pawnio-module.ps1')
    }
    & (Join-Path $PSScriptRoot 'ram-service.ps1') -Source $root
    if ($LASTEXITCODE) { Write-Warning "Le service RAM n'a pas pu être installé." }
}

Step 'Démarrage'
Start-Process $exe
Write-Host "Glint $version installé." -ForegroundColor Green
