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
$builtUninstaller = Join-Path $root 'target\release\uninstall.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Glint.lnk'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glint'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

function Step($text) { Write-Host "==> $text" -ForegroundColor Cyan }

if (-not $NoBuild) {
    Step 'Building (release)'
    Push-Location $root
    try { cargo build --release --locked; if ($LASTEXITCODE) { throw 'cargo build failed' } }
    finally { Pop-Location }
}
foreach ($f in $built, $builtUninstaller) { if (-not (Test-Path $f)) { throw "Executable not found: $f" } }

Step 'Closing Glint'
if (Test-Path $exe) { & $exe quit | Out-Null }
# Older builds don't understand `quit`: fall back to stopping the process.
Get-Process glint -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } |
    ForEach-Object { $_ | Stop-Process -Force; $_.WaitForExit(5000) | Out-Null }

Step "Installing to $dest"
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $built $exe -Force
Copy-Item $builtUninstaller (Join-Path $dest 'uninstall.exe') -Force
# Leftovers of older versions (the icon now lives inside the exe).
foreach ($old in 'glint.ico', 'uninstall.ps1', 'ram-service.ps1') {
    Remove-Item (Join-Path $dest $old) -ErrorAction SilentlyContinue
}
$version = [regex]::Match((Get-Content -Raw (Join-Path $root 'Cargo.toml')), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value

Step 'Start menu shortcut'
$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut($shortcut)
$lnk.TargetPath = $exe
$lnk.Arguments = 'settings'
$lnk.WorkingDirectory = $dest
$lnk.IconLocation = "$exe,0"
$lnk.Description = 'Glint – ultra-light RGB lighting control'
$lnk.Save()

Step '"Installed apps" entry'
New-Item -Force $uninstallKey | Out-Null
$size = [int]((Get-ChildItem $dest | Measure-Object Length -Sum).Sum / 1KB)
$props = @{
    DisplayName          = 'Glint'
    DisplayVersion       = $version
    Publisher            = 'Glint'
    DisplayIcon          = "$exe,0"
    InstallLocation      = $dest
    UninstallString      = "`"$dest\uninstall.exe`""
    QuietUninstallString = "`"$dest\uninstall.exe`" /quiet"
}
foreach ($k in $props.Keys) { Set-ItemProperty $uninstallKey $k $props[$k] }
Set-ItemProperty $uninstallKey EstimatedSize $size -Type DWord
Set-ItemProperty $uninstallKey NoModify 1 -Type DWord
Set-ItemProperty $uninstallKey NoRepair 1 -Type DWord

# Keep "start with Windows" pointing at the installed exe if it was enabled.
$run = (Get-ItemProperty $runKey -ErrorAction SilentlyContinue).Glint
if ($run -and $run -ne "`"$exe`"") { Set-ItemProperty $runKey Glint "`"$exe`"" }

if ($WithRam -or (Get-Service GlintRam -ErrorAction SilentlyContinue)) {
    Step 'RAM service (asks for administrator rights)'
    if (-not (Test-Path (Join-Path $root 'third_party\pawnio\SmbusI801.bin'))) {
        & (Join-Path $PSScriptRoot 'fetch-pawnio-module.ps1')
    }
    & (Join-Path $PSScriptRoot 'ram-service.ps1') -Source $root
    if ($LASTEXITCODE) { Write-Warning "The RAM service could not be installed." }
}

Step 'Starting Glint'
Start-Process $exe
Write-Host "Glint $version installed." -ForegroundColor Green
