<#
.SYNOPSIS
    CI only: installs Glint with Glint-Setup.exe --silent, checks everything
    an install creates, updates it in place, then uninstalls it and checks
    that nothing is left. Runs on a throwaway runner.
#>
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Version)

$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Glint'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Glint'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Glint.lnk'

function Check($ok, $what) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok  $what" }
function Install {
    # Not -Wait: it would also wait for the Glint the installer starts.
    $p = Start-Process $Exe -ArgumentList '--silent' -PassThru
    if (-not $p.WaitForExit(120000)) { throw 'FAILED: the silent install did not finish' }
    Get-Content (Join-Path $env:TEMP 'Glint-Setup.log') -ErrorAction SilentlyContinue | Out-Host
    Check ($p.ExitCode -eq 0) "silent install exits with 0 (got $($p.ExitCode))"
}
function Running { @(Get-Process glint -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dir\*" }) }

Install
Check (Test-Path "$dir\glint.exe") 'glint.exe installed'
Check (Test-Path "$dir\uninstall.exe") 'uninstall.exe installed'
Check (Test-Path "$dir\THIRD_PARTY_NOTICES.txt") 'third-party notices installed'
$entry = Get-ItemProperty $key
Check ($entry.DisplayName -eq 'Glint') 'Installed apps: name'
Check ($entry.Publisher -eq 'Glint') 'Installed apps: publisher'
Check ($entry.DisplayVersion -eq $Version) "Installed apps: version $Version"
Check ($entry.UninstallString -eq "`"$dir\uninstall.exe`"") 'Installed apps: uninstall command'
Check (Test-Path $lnk) 'Start-menu shortcut'
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk).TargetPath
Check ($target -eq "$dir\glint.exe") "shortcut target ($target)"
Check ((Get-ItemProperty $run).Glint -eq "`"$dir\glint.exe`"") 'start with Windows'
Start-Sleep -Seconds 2
Check ((Running).Count -ge 1) 'Glint is running'

Write-Host '--- update in place'
Install
Start-Sleep -Seconds 2
Check ((Running).Count -eq 1) 'exactly one Glint after the update'

Write-Host '--- uninstall'
Start-Process "$dir\uninstall.exe" -ArgumentList '/quiet' # it finishes from a copy in %TEMP%
$deadline = (Get-Date).AddSeconds(30)
while ((Test-Path $dir) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
Check (-not (Test-Path $dir)) 'program folder removed'
Check (-not (Test-Path $key)) 'Installed apps entry removed'
Check (-not (Test-Path $lnk)) 'shortcut removed'
Check ($null -eq (Get-ItemProperty $run).Glint) 'autostart removed'
Check ((Running).Count -eq 0) 'Glint stopped'
Write-Host 'End-to-end install / update / uninstall: all good.' -ForegroundColor Green
