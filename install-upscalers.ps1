<#
.SYNOPSIS
  Downloads the upscalers and model weights used by the Filter > AI Upscale menu into
  plugins\steppe next to photocraft.exe.

.DESCRIPTION
  1. AIProcess upscalers (Real-CUGAN, Real-ESRGAN, RealSR, SRMD, waifu2x: programs and
     models), from https://github.com/Nitch2024/AIProcess, into plugins\steppe\<tool>.
  2. Steppe for stable-diffusion.cpp (sd-cli.exe and its runtime DLLs), release
     v0.2.0-steppe of https://github.com/Nitch2024/stable-diffusion.cpp-steppe, into
     plugins\steppe\Steppe. An older Steppe there is replaced (models are kept).
  3. The Steppe weights and VAEs, from Hugging Face (the same files and URLs as the
     release's GetModelWeight.py), into plugins\steppe\Steppe\models.
  4. Background removal: sd-cli for BEN3 and BiRefNet, release v0.3.0-ben3 of
     https://github.com/Nitch2024/stable-diffusion.cpp-ben3, into plugins\steppe\BEN3,
     and their weights from Hugging Face (BEN3, the seven BiRefNet models and the ViTMatte refiner, about 3.5 GB).
  5. Image restoration: sd-cli for X-Restormer, NAFNet and DA-CLIP, release v0.4.0-ir of
     https://github.com/Nitch2024/stable-diffusion.cpp-ir, into plugins\steppe\IR, and
     their weights from the authors' Google Drive and Hugging Face, converted to IR\models\*.safetensors
     (needs Python; gdown, torch and safetensors are installed with pip if missing).

.PARAMETER RemoveBgModels
  Background-removal weights to download: all (default), or names among ben3, birefnet,
  birefnet-lite, birefnet-matting, birefnet-dynamic, birefnet-hr, birefnet-hr-matting,
  birefnet-lite-2k, vitmatte.

.PARAMETER RestoreModels
  Restoration weights (X-Restormer, NAFNet, DA-CLIP): all (default), or names among
  xrestormer-sr-x4, xrestormer-denoise, xrestormer-deblur, xrestormer-derain,
  xrestormer-dehaze, nafnet-sidd-width32, nafnet-sidd-width64, nafnet-gopro-width32,
  nafnet-gopro-width64, nafnet-reds-width64, nafnet-derain-small, nafnet-derain,
  nafnet-derain-large, daclip-uir.

  Files already complete are skipped and interrupted downloads resume, so the script can
  be run again at any time. It asks for administrator rights itself (Program Files).
  The Filter > AI Upscale menu entries are the .json files in plugins\steppe.

.PARAMETER SteppeModels
  Steppe weights to download: names or groups from GetModelWeight.py.
  Groups: wan, flux2, h3, base, all. Default: wan flux2 h3.

.PARAMETER Skip
  Parts to leave out: AIProcess, Steppe, Weights (Steppe's), BEN3, IR.

.PARAMETER Force
  Download and reinstall the AIProcess upscalers and sd-cli even if already installed
  (weights are always checked against their size and only fetched when missing).

.PARAMETER PhotoCraftDir
  PhotoCraft's folder (default: the folder this script is in).

.EXAMPLE
  .\install-upscalers.ps1
.EXAMPLE
  .\install-upscalers.ps1 -SteppeModels all
.EXAMPLE
  .\install-upscalers.ps1 -Skip AIProcess
#>
param(
    [string[]]$SteppeModels = @("wan", "flux2", "h3"),
    [ValidateSet("AIProcess", "Steppe", "Weights", "BEN3", "IR")][string[]]$Skip = @(),
    [string[]]$RemoveBgModels = @("all"),
    [string[]]$RestoreModels = @("all"),
    [switch]$Force,
    [string]$PhotoCraftDir = $PSScriptRoot
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"   # Invoke-WebRequest is very slow with its progress bar
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$AIProcessZip = "https://github.com/Nitch2024/AIProcess/archive/refs/heads/main.zip"
$SteppeVersion = "v0.2.0-steppe"
$Ben3Version = "v0.3.0-ben3"
$Ben3Zip = "https://github.com/Nitch2024/stable-diffusion.cpp-ben3/releases/download/$Ben3Version/stable-diffusion.cpp-ben3-2b98361-win-x64-vulkan.zip"
# Background-removal weights: name = Hugging Face repo, file there, local file (as the
# release's GetModelWeight.py).
$MattingWeights = [ordered]@{
    "ben3"                = @("PramaLLC/BEN3", "ben3.pth", "ben3.pth")
    "birefnet"            = @("ZhengPeng7/BiRefNet", "model.safetensors", "BiRefNet.safetensors")
    "birefnet-lite"       = @("ZhengPeng7/BiRefNet_lite", "model.safetensors", "BiRefNet_lite.safetensors")
    "birefnet-matting"    = @("ZhengPeng7/BiRefNet-matting", "model.safetensors", "BiRefNet-matting.safetensors")
    "birefnet-dynamic"    = @("ZhengPeng7/BiRefNet_dynamic", "model.safetensors", "BiRefNet_dynamic.safetensors")
    "birefnet-hr"         = @("ZhengPeng7/BiRefNet_HR", "model.safetensors", "BiRefNet_HR.safetensors")
    "birefnet-hr-matting" = @("ZhengPeng7/BiRefNet_HR-matting", "model.safetensors", "BiRefNet_HR-matting.safetensors")
    "birefnet-lite-2k"    = @("ZhengPeng7/BiRefNet_lite-2K", "model.safetensors", "BiRefNet_lite-2K.safetensors")
    "vitmatte"            = @("hustvl/vitmatte-small-composition-1k", "model.safetensors", "ViTMatte-small-composition-1k.safetensors")
}
$IrVersion = "v0.4.0-ir"
$IrZip = "https://github.com/Nitch2024/stable-diffusion.cpp-ir/releases/download/$IrVersion/stable-diffusion.cpp-ir-ff00653-win-x64-vulkan.zip"
# Restoration weights (Google Drive only, converted to safetensors by the release's scripts):
# name = local file stem, converter, Drive file id or X-Restormer folder path, extra converter args.
$IrXRestormerFolder = "https://drive.google.com/drive/folders/16WxegSAN_sescgrfW4ZMO4b6TcR_7T24"
$IrWeights = [ordered]@{
    "xrestormer-sr-x4"    = @("convert_xrestormer.py", "SR\net_g_latest.pth", "--scale", "4")
    "xrestormer-denoise"  = @("convert_xrestormer.py", "Denoising\denoise_300k.pth")
    "xrestormer-deblur"   = @("convert_xrestormer.py", "Deblurring\net_g_latest.pth")
    "xrestormer-derain"   = @("convert_xrestormer.py", "Deraining\net_g_155000.pth")
    "xrestormer-dehaze"   = @("convert_xrestormer.py", "Dehazing\dehaze_300k.pth")
    "nafnet-sidd-width32" = @("convert_nafnet.py", "1lsByk21Xw-6aW7epCwOQxvm6HYCQZPHZ")
    "nafnet-sidd-width64" = @("convert_nafnet.py", "14Fht1QQJ2gMlk4N1ERCRuElg8JfjrWWR")
    "nafnet-gopro-width32" = @("convert_nafnet.py", "1Fr2QadtDCEXg6iwWX8OzeZLbHOx2t5Bj")
    "nafnet-gopro-width64" = @("convert_nafnet.py", "1S0PVRbyTakYY9a82kujgZLbMihfNBLfC")
    "nafnet-reds-width64" = @("convert_nafnet.py", "14D4V4raNYIOhETfcuuLI3bGLB-OYIv6X")
    "nafnet-derain-small" = @("convert_nafnet.py", "dronefreak/clearview-derain-nafnet-small", "model.safetensors")
    "nafnet-derain"       = @("convert_nafnet.py", "dronefreak/clearview-derain-nafnet", "model.safetensors")
    "nafnet-derain-large" = @("convert_nafnet.py", "dronefreak/clearview-derain-nafnet-large", "model.safetensors")
    "daclip-uir"          = @("convert_daclip.py", "weblzw/daclip-uir-ViT-B-32-irsde", "daclip_ViT-B-32.pt", "universal-ir.pth", "--fp16")
}
$SteppeZip = "https://github.com/Nitch2024/stable-diffusion.cpp-steppe/releases/download/$SteppeVersion/stable-diffusion.cpp-steppe-362ae4c-win-x64-vulkan.zip"
$AIProcessTools = @(
    "realcugan-ncnn-vulkan-20220728-windows",
    "realesrgan-ncnn-vulkan-v0.2.0-windows",
    "realsr-ncnn-vulkan-20220728-windows",
    "srmd-ncnn-vulkan-20220728-windows",
    "waifu2x-ncnn-vulkan-20250504-windows"
)

# Same table as GetModelWeight.py in the Steppe release: name = folder, file, repository[, subfolder]
$HF = "https://huggingface.co"
$Weights = [ordered]@{
    "wan-200m"           = @("steppe", "steppe_wan_2_1_200M_1step.safetensors", "$HF/TensorForger/Steppe-Wan2.1", "")
    "wan-20m"            = @("steppe", "steppe_wan_2_1_20M_1step.safetensors", "$HF/TensorForger/Steppe-Wan2.1", "")
    "wan-200m-base"      = @("steppe", "steppe_wan_2_1_200M_base.safetensors", "$HF/TensorForger/Steppe-Wan2.1", "")
    "flux2-200m"         = @("steppe", "steppe_flux_2_200M_1step.safetensors", "$HF/TensorForger/Steppe-Flux.2", "")
    "flux2-20m"          = @("steppe", "steppe_flux_2_20M_1step.safetensors", "$HF/TensorForger/Steppe-Flux.2", "")
    "flux2-200m-base"    = @("steppe", "steppe_flux_2_200M_base.safetensors", "$HF/TensorForger/Steppe-Flux.2", "")
    "h3-flux2-200m"      = @("steppe", "steppe_h3_to_flux_2_200M_1step.safetensors", "$HF/TensorForger/Steppe-H3-to-Flux.2", "")
    "h3-flux2-200m-base" = @("steppe", "steppe_h3_to_flux_2_200M_base.safetensors", "$HF/TensorForger/Steppe-H3-to-Flux.2", "")
    "wan-vae"            = @("vae", "wan_2.1_vae.safetensors", "$HF/Comfy-Org/Wan_2.1_ComfyUI_repackaged", "split_files/vae/")
    "flux2-vae"          = @("vae", "flux2-vae.safetensors", "$HF/Comfy-Org/flux2-dev", "split_files/vae/")
    "h3-image-vae"       = @("vae", "minimax_h3_image_vae_fp16.safetensors", "$HF/Comfy-Org/MiniMax-H3-Image", "vae/")
}
$Groups = @{
    "wan"   = @("wan-vae", "wan-200m", "wan-20m")
    "flux2" = @("flux2-vae", "flux2-200m", "flux2-20m")
    "h3"    = @("h3-image-vae", "flux2-vae", "h3-flux2-200m")
    "base"  = @("wan-200m-base", "flux2-200m-base", "h3-flux2-200m-base")
    "all"   = @($Weights.Keys)
}

# ---------------------------------------------------------------- administrator rights

$plugin = Join-Path $PhotoCraftDir "plugins\steppe"
function Test-CanWrite([string]$dir) {
    try {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $probe = Join-Path $dir ".write-test"
        [IO.File]::WriteAllText($probe, "")
        Remove-Item $probe
        return $true
    } catch { return $false }
}
if (-not (Test-CanWrite $plugin)) {
    Write-Host "Administrator rights are needed to write to $plugin; asking..."
    $argsList = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-NoExit", "-File", "`"$PSCommandPath`"",
                  "-PhotoCraftDir", "`"$PhotoCraftDir`"", "-SteppeModels", ($SteppeModels -join ","))
    if ($Skip) { $argsList += @("-Skip", ($Skip -join ",")) }
    if ($Force) { $argsList += "-Force" }
    Start-Process powershell -Verb RunAs -ArgumentList $argsList
    return
}

# ---------------------------------------------------------------- helpers

function Format-MB([double]$bytes) { "{0:N1} MB" -f ($bytes / 1MB) }

# Size of the file at $url (after redirects), or $null if the server doesn't say.
function Get-RemoteSize([string]$url) {
    $req = [Net.HttpWebRequest]::Create($url)
    $req.Method = "HEAD"
    $req.UserAgent = "PhotoCraft-Steppe-installer/1.0"
    $resp = $req.GetResponse()
    try {
        $len = $resp.ContentLength
        if ($len -gt 0) { return $len }
        return $null
    } finally { $resp.Close() }
}

# Downloads $url to $path, skipping a complete file and resuming a ".part" file.
function Save-Url([string]$url, [string]$path) {
    $total = Get-RemoteSize $url
    if ((Test-Path $path) -and ($null -eq $total -or (Get-Item $path).Length -eq $total)) {
        Write-Host "  already present: $path"
        return
    }
    New-Item -ItemType Directory -Force -Path (Split-Path $path) | Out-Null
    $part = "$path.part"
    $done = if (Test-Path $part) { (Get-Item $part).Length } else { 0 }
    $req = [Net.HttpWebRequest]::Create($url)
    $req.UserAgent = "PhotoCraft-Steppe-installer/1.0"
    if ($done -gt 0 -and $total -and $done -lt $total) { $req.AddRange([long]$done) } else { $done = 0 }
    $resp = $req.GetResponse()
    try {
        if ($done -gt 0 -and [int]$resp.StatusCode -ne 206) { $done = 0 }
        $mode = if ($done -gt 0) { [IO.FileMode]::Append } else { [IO.FileMode]::Create }
        $out = [IO.File]::Open($part, $mode, [IO.FileAccess]::Write)
        $in = $resp.GetResponseStream()
        try {
            $buf = New-Object byte[] (1MB)
            $got = 0; $t0 = [Diagnostics.Stopwatch]::StartNew(); $last = 0
            while (($n = $in.Read($buf, 0, $buf.Length)) -gt 0) {
                $out.Write($buf, 0, $n); $got += $n
                if ($t0.ElapsedMilliseconds - $last -ge 1000) {
                    $last = $t0.ElapsedMilliseconds
                    $now = $done + $got
                    $pct = if ($total) { "{0,5:N1}%  " -f (100.0 * $now / $total) } else { "" }
                    $rate = Format-MB ($got / [Math]::Max($t0.Elapsed.TotalSeconds, 0.001))
                    $size = if ($total) { "{0} / {1}" -f (Format-MB $now), (Format-MB $total) } else { Format-MB $now }
                    Write-Host -NoNewline ("`r  {0}{1}  {2}/s   " -f $pct, $size, $rate)
                }
            }
            Write-Host ""
        } finally { $in.Close(); $out.Close() }
    } finally { $resp.Close() }
    if ($total -and (Get-Item $part).Length -ne $total) {
        throw "incomplete download ($((Get-Item $part).Length) of $total bytes); run the script again to resume"
    }
    Move-Item -Force $part $path
    Write-Host "  saved: $path"
}

# Extracts the zip at $zip and copies $pick (folders/files relative to the zip's single
# top folder, or everything) into $dest.
function Expand-Into([string]$zip, [string]$dest, [string[]]$pick) {
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("steppe-install-" + [Guid]::NewGuid().ToString("N"))
    try {
        Expand-Archive -Path $zip -DestinationPath $tmp
        $top = Get-ChildItem $tmp
        $root = if ($top.Count -eq 1 -and $top[0].PSIsContainer) { $top[0].FullName } else { $tmp }
        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        $items = if ($pick) { $pick | ForEach-Object { Join-Path $root $_ } } else { Get-ChildItem $root | ForEach-Object FullName }
        foreach ($i in $items) {
            if (-not (Test-Path $i)) { throw "expected $(Split-Path $i -Leaf) in $(Split-Path $zip -Leaf)" }
            Copy-Item -Recurse -Force $i $dest
            Write-Host "  installed: $(Join-Path $dest (Split-Path $i -Leaf))"
        }
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}

# ---------------------------------------------------------------- install

# Menu entries from before the scale moved into the dialogs (one file per size).
$oldEntries = "10-steppe-x2", "20-realcugan-x2", "20-realcugan-x3", "20-realcugan-x4", "30-realesrgan-x2",
    "30-realesrgan-x3", "30-realesrgan-x4", "40-realsr-x4", "50-srmd-x2", "50-srmd-x3", "50-srmd-x4", "60-waifu2x-x2"
foreach ($old in $oldEntries) {
    $f = Join-Path $plugin "$old.json"
    if (Test-Path $f) { Remove-Item -Force $f; Write-Host "Removed old menu entry $old.json" }
}

$downloads = Join-Path $plugin ".downloads"   # archives, removed once installed
$failed = @()
Write-Host "Installing into $plugin`n"

$haveTools = -not ($AIProcessTools | Where-Object { -not (Test-Path (Join-Path $plugin $_)) })
if ($Skip -notcontains "AIProcess" -and $haveTools -and -not $Force) {
    Write-Host "[AIProcess upscalers] already installed (use -Force to reinstall)"
} elseif ($Skip -notcontains "AIProcess") {
    Write-Host "[AIProcess upscalers] $AIProcessZip"
    try {
        $zip = Join-Path $downloads "AIProcess-main.zip"
        Save-Url $AIProcessZip $zip
        Expand-Into $zip $plugin $AIProcessTools
        Remove-Item -Force $zip
    } catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += "AIProcess" }
}

# Steppe\steppe-version.txt records the installed release; installs without it are older.
$steppeDir = Join-Path $plugin "Steppe"
$versionFile = Join-Path $steppeDir "steppe-version.txt"
$haveSteppe = (Test-Path (Join-Path $steppeDir "sd-cli.exe")) -and
    (Test-Path $versionFile) -and ((Get-Content $versionFile -Raw).Trim() -eq $SteppeVersion)
if ($Skip -notcontains "Steppe" -and $haveSteppe -and -not $Force) {
    Write-Host "`n[Steppe sd-cli $SteppeVersion] already installed (use -Force to reinstall)"
} elseif ($Skip -notcontains "Steppe") {
    Write-Host "`n[Steppe sd-cli $SteppeVersion] $SteppeZip"
    try {
        $zip = Join-Path $downloads (Split-Path $SteppeZip -Leaf)
        Save-Url $SteppeZip $zip
        Expand-Into $zip $steppeDir @()
        Set-Content -Path $versionFile -Value $SteppeVersion -Encoding ascii
        Remove-Item -Force $zip
    } catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += "Steppe" }
}

if ($Skip -notcontains "Weights") {
    $names = @()
    foreach ($m in $SteppeModels) {
        foreach ($item in ($m -split ",")) {
            $item = $item.Trim()
            if ($Groups.ContainsKey($item)) { $names += $Groups[$item] }
            elseif ($Weights.Contains($item)) { $names += $item }
            else { throw "unknown Steppe model '$item' (use: $(@($Groups.Keys) + @($Weights.Keys) -join ', '))" }
        }
    }
    $names = $names | Select-Object -Unique
    $models = Join-Path $plugin "Steppe\models"
    foreach ($name in $names) {
        $folder, $file, $repo, $sub = $Weights[$name]
        Write-Host "`n[$name] $file"
        try { Save-Url "$repo/resolve/main/$sub$file" (Join-Path (Join-Path $models $folder) $file) }
        catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += $name }
    }
}

if ($Skip -notcontains "BEN3") {
    # BEN3\ben3-version.txt records the installed release, as for Steppe.
    $ben3Dir = Join-Path $plugin "BEN3"
    $ben3VersionFile = Join-Path $ben3Dir "ben3-version.txt"
    $haveBen3 = (Test-Path (Join-Path $ben3Dir "sd-cli.exe")) -and
        (Test-Path $ben3VersionFile) -and ((Get-Content $ben3VersionFile -Raw).Trim() -eq $Ben3Version)
    if ($haveBen3 -and -not $Force) {
        Write-Host "`n[BEN3 sd-cli $Ben3Version] already installed (use -Force to reinstall)"
    } else {
        Write-Host "`n[BEN3 sd-cli $Ben3Version] $Ben3Zip"
        try {
            $zip = Join-Path $downloads (Split-Path $Ben3Zip -Leaf)
            Save-Url $Ben3Zip $zip
            Expand-Into $zip $ben3Dir @()
            Set-Content -Path $ben3VersionFile -Value $Ben3Version -Encoding ascii
            Remove-Item -Force $zip
        } catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += "BEN3" }
    }
    $wanted = if ($RemoveBgModels -contains "all") { @($MattingWeights.Keys) } else { $RemoveBgModels }
    foreach ($name in $wanted) {
        if (-not $MattingWeights.Contains($name)) { throw "unknown background-removal model '$name' (use: all, $(@($MattingWeights.Keys) -join ', '))" }
        $repo, $file, $local = $MattingWeights[$name]
        Write-Host "`n[$name] $local"
        try { Save-Url "https://huggingface.co/$repo/resolve/main/$file" (Join-Path $ben3Dir "models\matting\$local") }
        catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += $name }
    }
}

if ($Skip -notcontains "IR") {
    # IR\ir-version.txt records the installed release, as for BEN3.
    $irDir = Join-Path $plugin "IR"
    $irVersionFile = Join-Path $irDir "ir-version.txt"
    $haveIr = (Test-Path (Join-Path $irDir "sd-cli.exe")) -and
        (Test-Path $irVersionFile) -and ((Get-Content $irVersionFile -Raw).Trim() -eq $IrVersion)
    if ($haveIr -and -not $Force) {
        Write-Host "`n[IR sd-cli $IrVersion] already installed (use -Force to reinstall)"
    } else {
        Write-Host "`n[IR sd-cli $IrVersion] $IrZip"
        try {
            $zip = Join-Path $downloads (Split-Path $IrZip -Leaf)
            Save-Url $IrZip $zip
            Expand-Into $zip $irDir @()
            Set-Content -Path $irVersionFile -Value $IrVersion -Encoding ascii
            Remove-Item -Force $zip
        } catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += "IR" }
    }
    # The weights are PyTorch checkpoints on Google Drive: gdown fetches them and the
    # release's converters write IR\models\<name>.safetensors (needs Python with torch).
    $wanted = if ($RestoreModels -contains "all") { @($IrWeights.Keys) } else { $RestoreModels }
    $todo = @($wanted | Where-Object {
        if (-not $IrWeights.Contains($_)) { throw "unknown restoration model '$_' (use: all, $(@($IrWeights.Keys) -join ', '))" }
        $Force -or -not (Test-Path (Join-Path $irDir "models\$_.safetensors")) })
    foreach ($name in @($wanted | Where-Object { $todo -notcontains $_ })) { Write-Host "`n[$name] already converted" }
    if ($todo) {
        $py = @("py", "python") | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue } | Select-Object -First 1
        if (-not $py) {
            Write-Host "`n[restoration weights] Python is needed to convert them (https://www.python.org); skipped" -ForegroundColor Red
            $failed += $todo
        } else {
            # gdown and pip report progress on stderr, which "Stop" would turn into an error.
            $ErrorActionPreference = "Continue"
            & $py -c "import gdown, torch, safetensors" 2>$null
            if ($LASTEXITCODE -ne 0) {
                Write-Host "`n[restoration weights] installing gdown, torch and safetensors for $py"
                & $py -m pip install --quiet gdown torch safetensors
            }
            $irTmp = Join-Path $downloads "ir"
            New-Item -ItemType Directory -Force (Join-Path $irDir "models"), $irTmp | Out-Null
            $xrDir = Join-Path $irTmp "X-Restormer"
            if (@($todo | Where-Object { $IrWeights[$_][0] -eq "convert_xrestormer.py" })) {
                Write-Host "`n[X-Restormer] downloading the authors' Google Drive folder (5 x 104 MB)"
                & $py -m gdown --folder $IrXRestormerFolder -O $xrDir
            }
            foreach ($name in $todo) {
                $conv, $src, $extra = $IrWeights[$name]
                Write-Host "`n[$name]"
                try {
                    if ($src -like "*/*") {
                        # Hugging Face: src is the repo, extra the files (DA-CLIP merges two).
                        $pth = @($extra | Where-Object { $_ -notlike "--*" } | ForEach-Object {
                            $f = Join-Path $irTmp "$name-$_"
                            Save-Url "https://huggingface.co/$src/resolve/main/$_" $f
                            $f })
                        $extra = @($extra | Where-Object { $_ -like "--*" })
                    } elseif ($conv -eq "convert_nafnet.py") {
                        $pth = Join-Path $irTmp "$name.pth"
                        & $py -m gdown $src -O $pth
                    } else { $pth = Join-Path $xrDir $src }
                    foreach ($f in $pth) { if (-not (Test-Path $f)) { throw "download failed" } }
                    & $py (Join-Path $irDir $conv) $pth (Join-Path $irDir "models\$name.safetensors") @($extra | Where-Object { $_ })
                    if ($LASTEXITCODE -ne 0) { throw "conversion failed" }
                } catch { Write-Host "  failed: $_" -ForegroundColor Red; $failed += $name }
            }
            Remove-Item -Recurse -Force $irTmp -ErrorAction SilentlyContinue
            $ErrorActionPreference = "Stop"
        }
    }
}

if ((Test-Path $downloads) -and -not (Get-ChildItem $downloads)) { Remove-Item $downloads }
Write-Host ""
if ($failed) {
    Write-Host "Failed: $($failed -join ', '). Run the script again to retry (downloads resume)." -ForegroundColor Red
    exit 1
}
Write-Host "Done. Restart PhotoCraft to use the Filter > AI Upscale, AI Remove Background, AI Denoise, AI Derain, AI Dehaze and AI Deblur menus." -ForegroundColor Green
