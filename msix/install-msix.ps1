# Registers btshare-win with a sparse MSIX package identity so Windows grants
# `phoneLineTransportManagement` for Bluetooth Hands-Free (HFP calls & mic).
# Requires Windows Developer Mode enabled (Settings -> System -> For developers).
# No self-signed certificate or admin prompt required in Developer Mode.
param(
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

if ($Uninstall) {
    Get-AppxPackage -Name "btshare-win" -ErrorAction SilentlyContinue | Remove-AppxPackage
    Write-Host "Removed btshare-win sparse MSIX package."
    exit 0
}

$devMode = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock" -ErrorAction SilentlyContinue).AllowDevelopmentWithoutDevLicense
if ($devMode -ne 1) {
    Write-Host "Developer Mode is currently OFF." -ForegroundColor Yellow
    Write-Host "Turn it ON first: Settings -> System -> For developers -> Developer Mode."
    Start-Process "ms-settings:developers"
    exit 1
}

$root = Split-Path -Parent $PSScriptRoot
$externalDir = Join-Path $root "target\release"
if (-not (Test-Path (Join-Path $externalDir "btshare-win.exe"))) {
    throw "btshare-win.exe not found in $externalDir. Run 'cargo build --release' first."
}

$stage = Join-Path $PSScriptRoot "out\pkg"
Remove-Item -Recurse -Force (Join-Path $PSScriptRoot "out") -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $stage "Assets") | Out-Null
Copy-Item (Join-Path $PSScriptRoot "AppxManifest.xml") (Join-Path $stage "AppxManifest.xml") -Force

# Generate a simple 150x150 green-dot Logo.png for the registered package.
Add-Type -AssemblyName System.Drawing
$bmp = New-Object System.Drawing.Bitmap 150, 150
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$g.Clear([System.Drawing.Color]::FromArgb(255, 24, 24, 28))
$brush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 34, 197, 94))
$g.FillEllipse($brush, 35, 35, 80, 80)
$brush.Dispose()
$g.Dispose()
$bmp.Save((Join-Path $stage "Assets\Logo.png"), [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()

Get-AppxPackage -Name "btshare-win" -ErrorAction SilentlyContinue | Remove-AppxPackage
Add-AppxPackage -Register (Join-Path $stage "AppxManifest.xml") -ExternalLocation $externalDir

$pkg = Get-AppxPackage -Name "btshare-win"
Write-Host "Registered $($pkg.PackageFullName)!" -ForegroundColor Green
Write-Host "Launch from Start Menu or run: explorer.exe shell:AppsFolder\$($pkg.PackageFamilyName)!BtShareWin"
