<#
.SYNOPSIS
    CI only: starts the installer window (--dry-run, changes nothing) and
    saves a screenshot of it, so every build can be looked at.
#>
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Out)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$p = Start-Process $Exe -ArgumentList '--dry-run' -PassThru
Start-Sleep -Seconds 5
try {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
} finally {
    $p | Stop-Process -Force -ErrorAction SilentlyContinue
}
