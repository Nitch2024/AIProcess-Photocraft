# AIProcess PhotoCraft
PhotoCraft plug-in to run external local AI processing tools and filters

This is an experimental build: PhotoCraft does not support, out of the box, plug-ins able to run accelerated AI models. This plug-in gets in by loading as a DLL next to `photocraft.exe` and hooking into PhotoCraft at runtime, so a PhotoCraft update may stop it from loading (it then shows a message and PhotoCraft runs normally).

Tested with PhotoCraft 0.24.2 on Windows.

# Current supported tools
[Real-CUGAN by Nihui](https://github.com/nihui/realcugan-ncnn-vulkan)  
[RealSR by Nihui](https://github.com/nihui/realsr-ncnn-vulkan)  
[Waifu2x by Nihui](https://github.com/nihui/waifu2x-ncnn-vulkan)  
[Real-ESRGAN by Xinntao](https://github.com/xinntao/Real-ESRGAN-ncnn-vulkan)  
[Additional Real-ESRGAN weights by Nenotriple](https://github.com/Nenotriple/gimp_upscale)  
[SRMD by Nihui](https://github.com/nihui/srmd-ncnn-vulkan)  
[Steppe by TensorForger](https://github.com/TensorForger/ComfyUI-Steppe), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  
[BEN3 background removal by Prama LLC](https://github.com/PramaLLC/BEN3), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  
[BiRefNet background removal by Peng Zheng et al.](https://github.com/ZhengPeng7/BiRefNet), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  
[X-Restormer image restoration by Xiangyu Chen et al.](https://github.com/Andrew0613/X-Restormer), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  
[NAFNet image restoration by Liangyu Chen et al.](https://github.com/megvii-research/NAFNet), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  
[ClearView NAFNet deraining models by dronefreak](https://github.com/dronefreak/clearview), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  
[DA-CLIP universal image restoration by Ziwei Luo et al.](https://github.com/Algolzw/daclip-uir), run with [stable-diffusion.cpp by leejet](https://github.com/leejet/stable-diffusion.cpp)  

# Download Release and Install
1. Close PhotoCraft
2. Download the latest release zip from the Releases page of this repository
3. Extract all the files from the zip into the PhotoCraft folder (where `photocraft.exe` is), keeping its folders: it holds `dxgi.dll`, `install-upscalers.ps1` and the `plugins\steppe` folder (administrator rights needed)
4. Run `install-upscalers.ps1` from the PhotoCraft folder to download the upscalers and weights (the X-Restormer, NAFNet and DA-CLIP weights are converted with Python, which must be installed)
5. Run or restart PhotoCraft

# Build and Install
1. Close PhotoCraft
2. Build the plug-in (needs Rust with the `wasm32-unknown-unknown` target):
   `cargo build --release --target wasm32-unknown-unknown` in `wasm-stub`, then `cargo build --release` in `menu-hook`
3. Run `install-to-photocraft.ps1` as administrator: it copies the DLL next to `photocraft.exe` (as `dxgi.dll`) and the menu entries into `plugins\steppe`
4. Run `install-upscalers.ps1` from the PhotoCraft folder to download the upscalers and weights (the X-Restormer, NAFNet and DA-CLIP weights are converted with Python, which must be installed)
5. Run or restart PhotoCraft

# Usage
1. Open an image
2. Go to the Filter menu, then AI Upscale (pick the algorithm, then the scale and model in its dialog), AI Remove Background (BEN3, or BiRefNet with its model picked in the dialog), or AI Denoise, AI Derain, AI Dehaze and AI Deblur (X-Restormer, NAFNet and DA-CLIP)
3. Change the options as desired and click Ok

The result is added as a new layer (a transparent cut-out for background removal). Progress shows in the status bar.
