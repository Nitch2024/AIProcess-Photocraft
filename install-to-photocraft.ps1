# Installs the Steppe plug-in into PhotoCraft's folder. Run as administrator
# (Program Files needs it), with PhotoCraft closed:
#   powershell -ExecutionPolicy Bypass -File install-to-photocraft.ps1
#
#   menu-hook\target\release\steppe_menu.dll  -> <PhotoCraft>\dxgi.dll
#   filters\*.json                            -> <PhotoCraft>\plugins\steppe\
# Every .json in plugins\steppe is a menu entry, so nothing else there may be .json.
# Re-run after rebuilding the DLL or editing filters here.
param(
    [string]$PhotoCraftDir = "C:\Program Files\ArtCraft\PhotoCraft"
)
$ErrorActionPreference = "Stop"
$src = $PSScriptRoot
$dll = Join-Path $src "menu-hook\target\release\steppe_menu.dll"
if (-not (Test-Path $dll)) { throw "Build the DLL first: cargo build --release (in menu-hook)" }
if (Get-Process photocraft -ErrorAction SilentlyContinue) { throw "Close PhotoCraft first (it keeps dxgi.dll in use)." }

$plugin = Join-Path $PhotoCraftDir "plugins\steppe"
New-Item -ItemType Directory -Force -Path $plugin | Out-Null
Copy-Item -Force $dll (Join-Path $PhotoCraftDir "dxgi.dll")
# The filter files are all ours: replace the whole set, so removed entries disappear.
Get-ChildItem $plugin -Filter *.json -File | Remove-Item -Force
Copy-Item -Force (Join-Path $src "filters\*.json") $plugin
Copy-Item -Force (Join-Path $src "install-upscalers.ps1") $PhotoCraftDir

# Older layouts: filters in a subfolder, and the Python bridge's config.json (which
# would now be read as a broken filter).
foreach ($old in (Join-Path $plugin "filters"), (Join-Path $plugin "config.json"), (Join-Path $plugin "README.md"), (Join-Path $PhotoCraftDir "plugins-readme.md")) {
    if (Test-Path $old) { Remove-Item -Recurse -Force $old; Write-Host "Removed old $old" }
}

Write-Host "Installed:"
Write-Host "  $(Join-Path $PhotoCraftDir 'dxgi.dll')"
Write-Host "  $(Join-Path $PhotoCraftDir 'install-upscalers.ps1')"
Get-ChildItem $plugin -Filter *.json | ForEach-Object { Write-Host "  $($_.FullName)" }
