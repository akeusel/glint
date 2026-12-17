<#
.SYNOPSIS
    Downloads the latest Glint-Setup.exe from GitHub, checks it, and opens it.

.DESCRIPTION
    For a one-line install or update from PowerShell:

        irm https://raw.githubusercontent.com/akeusel/glint/main/scripts/get.ps1 | iex

    - Downloads Glint-Setup.exe and its SHA-256 from the latest GitHub release
      into a fresh private folder in %TEMP%.
    - Refuses to run it if the hash does not match.
    - Opens the installer window, waits for it, then deletes the download.
    Nothing runs elevated here; the installer asks only if you turn on RAM
    lighting.
#>
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # Invoke-WebRequest is much faster without the progress bar
$base = 'https://github.com/akeusel/glint/releases/latest/download'
$dir = Join-Path ([IO.Path]::GetTempPath()) ('Glint-Setup-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $dir | Out-Null
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $exe = Join-Path $dir 'Glint-Setup.exe'
    $sum = Join-Path $dir 'Glint-Setup.exe.sha256'
    Write-Host 'Downloading Glint...' -ForegroundColor Cyan
    Invoke-WebRequest "$base/Glint-Setup.exe" -OutFile $exe -UseBasicParsing
    Invoke-WebRequest "$base/Glint-Setup.exe.sha256" -OutFile $sum -UseBasicParsing

    $expected = ((Get-Content $sum -Raw).Trim() -split '\s+')[0].ToLower()
    $actual = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
    if ($expected -ne $actual) { throw "Glint-Setup.exe does not match its published SHA-256: not running it." }

    # Same approach as other unsigned tools (e.g. rvt-mcp's install.ps1): no
    # "downloaded from the Internet" mark on the verified file.
    Unblock-File $exe
    Write-Host 'Opening the installer.' -ForegroundColor Cyan
    # WaitForExit, not -Wait: -Wait would also wait for the Glint it starts.
    (Start-Process $exe -PassThru).WaitForExit()
} finally {
    Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
}
