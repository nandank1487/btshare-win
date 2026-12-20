# Packages a ready-to-run portable Windows release zip in dist\btshare-win-win64.zip
$ErrorActionPreference = "Stop"

cargo test --release
cargo build --release

$stage = "dist\btshare-win-win64"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item "target\release\btshare-win.exe" "$stage\btshare-win.exe" -Force
Copy-Item "README.md" "$stage\README.md" -Force

Compress-Archive -Path "$stage\*" -DestinationPath "dist\btshare-win-win64.zip" -Force
Write-Host "Created dist\btshare-win-win64.zip and target\release\btshare-win.exe"
