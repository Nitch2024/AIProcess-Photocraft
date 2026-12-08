"""Writes the Filter > AI Upscale and AI Remove Background entries: one JSON file per
tool, with the options (scale included) shown in PhotoCraft's dialog. Run from this
folder: python make_filters.py (it replaces the .json files here).

The document is resized to the size of the tool's result, so an entry has no fixed
scale. A model that doesn't exist at the chosen scale is reported as unavailable
(through "requires"). Denoise choices are sorted alphabetically (numbers in natural order), tile sizes
numerically with Auto first."""
import json
import re
from pathlib import Path

here = Path(__file__).parent
CUGAN = "realcugan-ncnn-vulkan-20220728-windows/realcugan-ncnn-vulkan.exe"
ESRGAN = "realesrgan-ncnn-vulkan-v0.2.0-windows/realesrgan-ncnn-vulkan.exe"
REALSR = "realsr-ncnn-vulkan-20220728-windows/realsr-ncnn-vulkan.exe"
SRMD = "srmd-ncnn-vulkan-20220728-windows/srmd-ncnn-vulkan.exe"
WAIFU = "waifu2x-ncnn-vulkan-20250504-windows/waifu2x-ncnn-vulkan.exe"
STEPPE = "Steppe/sd-cli.exe"
NCNN_IO = ["-i", "{input}", "-o", "{output}"]
files = {}


def natural(label):
    """Alphabetical, with numbers compared as numbers ("Denoise 2" before "Denoise 10")."""
    return [int(t) if t.isdigit() else t.lower() for t in re.split(r"(\d+)", label)]


def denoise(choices, default):
    return {"type": "choice", "default": default, "choices": dict(sorted(choices.items(), key=lambda kv: natural(kv[0])))}


def tile(sizes, auto_value, default="Auto"):
    """Tile size choice: Auto first, then the sizes in numeric order."""
    choices = {"Auto": auto_value, **{str(n): str(n) for n in sorted(sizes)}}
    return {"type": "choice", "default": default, "showInLayerName": False, "choices": choices}


NCNN_TILE = tile([32, 64, 128, 256, 512], "0")  # ncnn-vulkan tools: -t 0 = automatic


def scales(*ns, default=None):
    """Scale choice ("x2" -> "2"), shown in the dialog and in the layer name."""
    return {"type": "choice", "default": f"x{default or ns[0]}", "choices": {f"x{n}": str(n) for n in ns}}


def entry(stem, label, description, command, args, options, progress="percent", requires=None, menu=None, layer_name=None):
    f = {"label": label, "description": description, "command": command,
         "args": args, "progress": progress, "options": options}
    if menu:
        f["menu"] = menu
    if layer_name:
        f["layerName"] = layer_name
    if requires:
        f["requires"] = requires
    files[stem] = f


# Steppe (stable-diffusion.cpp latent upscalers): x2 models. sd-cli has no "auto" tile
# size (0 disables tiling), so Auto leaves the option out and sd-cli uses its default.
steppe_models = {
    "Wan 200m": {"model": "steppe_wan_2_1_200M_1step", "vae": "wan_2.1_vae"},
    "Wan 20m lite": {"model": "steppe_wan_2_1_20M_1step", "vae": "wan_2.1_vae"},
    "Flux.2 200m": {"model": "steppe_flux_2_200M_1step", "vae": "flux2-vae"},
    "Flux.2 20m lite": {"model": "steppe_flux_2_20M_1step", "vae": "flux2-vae"},
}
steppe_tile = {"type": "choice", "default": "Auto", "showInLayerName": False,
               "choices": {"Auto": [], **{str(n): ["--upscale-tile-size", str(n)] for n in (32, 64, 128)}}}
entry("10-steppe", "Steppe", "Steppe latent upscaler (stable-diffusion.cpp)", STEPPE,
      ["-M", "upscale", "--upscale-model", "{command_dir}/models/steppe/{model.model}.safetensors",
       "--vae", "{command_dir}/models/vae/{model.vae}.safetensors", "-i", "{input}", "-o", "{output}", "{tileSize}"],
      {"scale": scales(2), "model": {"type": "choice", "default": "Wan 200m", "choices": steppe_models}, "tileSize": steppe_tile},
      progress="sd-cli",
      requires=["{command_dir}/models/steppe/{model.model}.safetensors", "{command_dir}/models/vae/{model.vae}.safetensors"])

# Real-CUGAN: -n -1 loads the "conservative" model and 0 "no-denoise" (despite its README).
cugan_noise = {"No denoise": {"value": "0", "file": "no-denoise"}, "Conservative": {"value": "-1", "file": "conservative"},
               "Denoise 1x": {"value": "1", "file": "denoise1x"}, "Denoise 2x": {"value": "2", "file": "denoise2x"},
               "Denoise 3x": {"value": "3", "file": "denoise3x"}}
# Standard has every denoise level at x2 and No denoise, Conservative and Denoise 3x at
# x3 and x4; Pro has x2 and x3; Basic (no-denoise only) x2.
entry("20-realcugan", "Real-CUGAN", "Real-CUGAN (anime and illustrations)", CUGAN,
      NCNN_IO + ["-s", "{scale}", "-m", "{model}", "-n", "{denoise}", "-t", "{tileSize}"],
      {"scale": scales(2, 3, 4),
       "model": {"type": "choice", "default": "Standard",
                 "choices": {"Standard": "models-se", "Pro": "models-pro", "Basic": "models-nose"}},
       "denoise": denoise(cugan_noise, "No denoise"),
       "tileSize": NCNN_TILE},
      requires=["{command_dir}/{model}/up{scale}x-{denoise.file}.bin"])

# Real-ESRGAN: Anime video v3 has x2, x3 and x4 models; the others are x4 only.
# "x<n>" fields name the model file for each scale it has (nested placeholder
# {model.x{scale}}: left unfilled, hence missing, when the model lacks that scale).
x4_models = {"General (x4plus)": "realesrgan-x4plus", "Anime (x4plus anime)": "realesrgan-x4plus-anime",
             "General v3": "RealESRGAN_General_x4_v3", "Anime sharp": "AnimeSharp-4x", "Ultra sharp": "UltraSharp-4x"}
esrgan_models = {**{k: {"value": v, "x4": v} for k, v in x4_models.items()},
                 "Anime video v3": {"value": "realesr-animevideov3", **{f"x{n}": f"realesr-animevideov3-x{n}" for n in (2, 3, 4)}}}
entry("30-realesrgan", "Real-ESRGAN", "Real-ESRGAN", ESRGAN,
      NCNN_IO + ["-n", "{model}", "-s", "{scale}", "-t", "{tileSize}"],
      {"scale": scales(2, 3, 4, default=4),
       "model": {"type": "choice", "default": "General (x4plus)", "choices": esrgan_models}, "tileSize": NCNN_TILE},
      requires=["{command_dir}/models/{model.x{scale}}.bin"])

# RealSR: x4 models only.
entry("40-realsr", "RealSR", "RealSR (photos)", REALSR, NCNN_IO + ["-s", "4", "-m", "{model}", "-t", "{tileSize}"],
      {"scale": scales(4), "model": {"type": "choice", "default": "Photos with jpeg artifacts",
                 "choices": {"Photos with jpeg artifacts": "models-DF2K_JPEG", "Clean photos": "models-DF2K"}},
       "tileSize": NCNN_TILE})

# SRMD: x2, x3 and x4 models; denoise level -1 uses the noise-free model; default 3.
srmd_noise = {"None (noise-free model)": "-1", **{f"Denoise {n}": str(n) for n in range(11)}}
entry("50-srmd", "SRMD", "SRMD", SRMD,
      NCNN_IO + ["-s", "{scale}", "-m", "models-srmd", "-n", "{denoise}", "-t", "{tileSize}"],
      {"scale": scales(2, 3, 4), "denoise": denoise(srmd_noise, "Denoise 3"), "tileSize": NCNN_TILE})

# waifu2x: x2 models.
waifu_models = {"Cunet": "models-cunet", "Upconv7 anime": "models-upconv_7_anime_style_art_rgb", "Upconv7 photo": "models-upconv_7_photo"}
waifu_noise = {"No denoise": "-1", "Denoise 0": "0", "Denoise 1": "1", "Denoise 2": "2", "Denoise 3": "3"}
entry("60-waifu2x", "waifu2x", "waifu2x (anime and illustrations)", WAIFU,
      NCNN_IO + ["-s", "2", "-m", "{model}", "-n", "{denoise}", "-t", "{tileSize}"],
      {"scale": scales(2), "model": {"type": "choice", "default": "Cunet", "choices": waifu_models},
       "denoise": denoise(waifu_noise, "Denoise 0"), "tileSize": NCNN_TILE})
# waifu2x at 1x: denoise only. Only Cunet ships the 1x models (noise0-3_model).
entry("80b-waifu2x-denoise", "waifu2x", "waifu2x denoising at 1x (anime and illustrations)", WAIFU,
      NCNN_IO + ["-s", "1", "-m", "models-cunet", "-n", "{denoise}", "-t", "{tileSize}"],
      {"denoise": denoise({k: v for k, v in waifu_noise.items() if v != "-1"}, "Denoise 1"), "tileSize": NCNN_TILE},
      menu="AI Denoise", layer_name="waifu2x Denoise",
      requires=["{command_dir}/models-cunet/noise{denoise}_model.bin"])

# ViTMatte refiner (v0.3.0-ben3): refines the BEN3/BiRefNet mask's edges; the trimap's
# unknown band is trimapRadius pixels on each side of the coarse edge (sd-cli accepts 0-256).
REFINER = {
    "mattingRefiner": {"type": "bool", "default": True, "showInLayerName": False,
                       "args": ["--matting-refiner", "{command_dir}/models/matting/ViTMatte-small-composition-1k.safetensors",
                                "--trimap-radius", "{trimapRadius}"]},
    "trimapRadius": {"type": "int", "default": 8, "min": 0, "max": 256, "showInLayerName": False},
}

# BEN3 (stable-diffusion.cpp-ben3): background removal, same size, RGBA cut-out.
# Its own sd-cli build lives in BEN3\; the inference size is a multiple of 16.
BEN3 = "BEN3/sd-cli.exe"
entry("70-ben3", "BEN3", "BEN3 background removal by Prama LLC", BEN3,
      ["-M", "remove_bg", "-m", "{command_dir}/models/matting/ben3.pth", "-i", "{input}", "-o", "{output}",
       "--matting-size", "{mattingSize}"],
      {"mattingSize": {"type": "choice", "default": "1024", "showInLayerName": False,
                       "choices": {str(n): str(n) for n in (512, 768, 1024, 1536, 2048)}}, **REFINER},
      progress="sd-cli", menu="AI Remove Background",
      requires=["{command_dir}/models/matting/ben3.pth"])

# BiRefNet (same sd-cli as BEN3, v0.2.0-ben3): one entry, the model picked in the dialog,
# each run at the size it was trained for. Labels avoid inner capitals (PhotoCraft
# spaces them out).
def bire(file, size, height=None):
    return {"value": file, "file": file + ".safetensors", "size": str(size), "height": str(height or size)}
birefnet_models = {
    "General": bire("BiRefNet", 1024),
    "Lite (fastest)": bire("BiRefNet_lite", 1024),
    "Matting (hair, fur)": bire("BiRefNet-matting", 1024),
    "Dynamic": bire("BiRefNet_dynamic", 1024),
    "High resolution": bire("BiRefNet_HR", 2048),
    "High resolution matting": bire("BiRefNet_HR-matting", 2048),
    "Lite wide (2560x1440)": bire("BiRefNet_lite-2K", 2560, 1440),
}
entry("71-birefnet", "BiRefNet", "BiRefNet background removal by Peng Zheng et al.", BEN3,
      ["-M", "remove_bg", "-m", "{command_dir}/models/matting/{model.file}", "-i", "{input}", "-o", "{output}",
       "--matting-size", "{model.size}", "--matting-height", "{model.height}"],
      {"model": {"type": "choice", "default": "General", "choices": birefnet_models}, **REFINER},
      progress="sd-cli", menu="AI Remove Background",
      requires=["{command_dir}/models/matting/{model.file}"])

# Image restoration (stable-diffusion.cpp-ir, v0.2.0-ir): X-Restormer (one model per task,
# SR is x4) and NAFNet (camera noise, motion blur), all through sd-cli's upscale mode.
# Its own sd-cli lives in IR\, the converted weights in IR\models\.
IR = "IR/sd-cli.exe"
ir_tile = {"type": "choice", "default": "Auto", "showInLayerName": False,
           "choices": {"Auto": [], **{str(n): ["--upscale-tile-size", str(n)] for n in (512, 768, 1024, 2048, 4096)}}}
def restore(stem, label, task, description, menu, models, default=None, scale=None, tile=None):
    """models: label -> weights file stem in IR/models (one model: no model choice)."""
    opts = {}
    if scale:
        opts["scale"] = scales(scale)
    if len(models) > 1:
        opts["model"] = {"type": "choice", "default": default or next(iter(models)), "choices": models}
        weights = "{model}"
    else:
        weights = next(iter(models.values()))
    t = dict(ir_tile, default=tile) if tile else ir_tile
    opts["tileSize"] = t
    entry(stem, label, description, IR,
          ["-M", "upscale", "--upscale-model", "{command_dir}/models/" + weights + ".safetensors",
           "-i", "{input}", "-o", "{output}", "{tileSize}"],
          opts, progress="sd-cli", menu=menu, layer_name=f"{label} {task}", requires=["{command_dir}/models/" + weights + ".safetensors"])

XR = "X-Restormer image restoration by Xiangyu Chen et al."
NAF = "NAFNet image restoration by Liangyu Chen et al."
restore("45-xrestormer-sr", "X-Restormer", "SR", XR, None, {"SR": "xrestormer-sr-x4"}, scale=4)
restore("80-xrestormer-denoise", "X-Restormer", "Denoise", XR, "AI Denoise", {"Denoise": "xrestormer-denoise"})
restore("81-nafnet-denoise", "NAFNet", "Denoise", NAF, "AI Denoise",
        {"Width 64": "nafnet-sidd-width64", "Width 32 fast": "nafnet-sidd-width32"})
restore("82-xrestormer-derain", "X-Restormer", "Derain", XR, "AI Derain", {"Derain": "xrestormer-derain"})
# Dehazing needs the whole image in one tile (tiles drift visibly).
# ClearView's NAFNet deraining models (v0.4.0-ir), trained on synthetic and real rain.
restore("82b-nafnet-derain", "NAFNet", "Derain", "NAFNet deraining (ClearView by dronefreak)", "AI Derain",
        {"Mid": "nafnet-derain", "Large": "nafnet-derain-large", "Small fast": "nafnet-derain-small"})
restore("83-xrestormer-dehaze", "X-Restormer", "Dehaze", XR, "AI Dehaze", {"Dehaze": "xrestormer-dehaze"}, tile="4096")
restore("84-xrestormer-deblur", "X-Restormer", "Deblur", XR, "AI Deblur", {"Deblur": "xrestormer-deblur"})
restore("85-nafnet-deblur", "NAFNet", "Deblur", NAF, "AI Deblur",
        {"Motion blur": "nafnet-gopro-width64", "Motion blur fast": "nafnet-gopro-width32",
         "Motion blur and JPEG": "nafnet-reds-width64"})

# DA-CLIP (v0.3.0-ir): one model that detects the degradation itself (noise, blur, JPEG,
# haze, rain, raindrops, low light, shadows, snow), so it is offered in every restoration
# menu. Slow: 100 diffusion steps per 512 tile.
DAC = "DA-CLIP universal image restoration by Ziwei Luo et al. (slow)"
for stem, task, menu in (("86-daclip-denoise", "Denoise", "AI Denoise"), ("87-daclip-derain", "Derain", "AI Derain"),
                         ("88-daclip-dehaze", "Dehaze", "AI Dehaze"), ("89-daclip-deblur", "Deblur", "AI Deblur")):
    restore(stem, "DA-CLIP", task, DAC, menu, {"Universal": "daclip-uir"})

for old in here.glob("*.json"):
    old.unlink()
for stem, f in files.items():
    (here / f"{stem}.json").write_text(json.dumps(f, indent=2) + "\n", encoding="utf-8")
print(len(files), "filter files written:", ", ".join(files))
