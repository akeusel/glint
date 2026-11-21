<#
.SYNOPSIS
    Uninstalls Glint for the current user.

.DESCRIPTION
    Closes Glint (lighting goes back to the device firmware), removes the
    program, the Start-menu shortcut, the autostart entry and the
    "Installed apps" entry. Settings in %APPDATA%\Glint are kept unless
    -RemoveSettings is given.
#>
[CmdletBinding()]
param([switch]$Quiet, [switch]$RemoveSettings)

$ErrorActionPreference = 'Continue'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\Glint'
$exe = Join-Path $dest 'glint.exe'

if (-not $Quiet) {
    Add-Type -AssemblyName System.Windows.Forms
    $answer = [System.Windows.Forms.MessageBox]::Show(
        'Désinstaller Glint ? Vos réglages seront conservés.', 'Glint', 'YesNo', 'Question')
    if ($answer -ne 'Yes') { exit 1 }
}

if (Test-Path $exe) { & $exe quit | Out-Null }
Get-Process glint -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force

if (Get-Service GlintRam -ErrorAction SilentlyContinue) {
    & (Join-Path $dest 'ram-service.ps1') -Uninstall
}

Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' Glint -ErrorAction SilentlyContinue
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glint' -Recurse -ErrorAction SilentlyContinue
Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'Glint.lnk') -ErrorAction SilentlyContinue

Set-Location $env:TEMP # this script lives in $dest: step out before deleting it
Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
if ($RemoveSettings) { Remove-Item (Join-Path $env:APPDATA 'Glint') -Recurse -Force -ErrorAction SilentlyContinue }

if (-not $Quiet) {
    [System.Windows.Forms.MessageBox]::Show('Glint a été désinstallé.', 'Glint') | Out-Null
}
