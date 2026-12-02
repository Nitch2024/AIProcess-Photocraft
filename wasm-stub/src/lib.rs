//! PhotoCraft plug-in ABI v1 (worked out from PhotoCraft's loader messages):
//!   memory                         exported linear memory
//!   pc_abi_version() -> i32        1
//!   pc_manifest()    -> i64        (length << 32) | pointer of the manifest JSON
//!   pc_alloc(i32)    -> i32        buffer for the host (pixels), 0 = out of memory
//!   pc_filter(8 x i32) -> i32      0 = success
//!
//! The manifest lives in MANIFEST: the Steppe DLL finds the marker in a copy of this
//! module's bytes and overwrites the buffer with a real manifest, padded with spaces
//! (trailing whitespace is valid JSON). pc_filter leaves the pixels as they are: the
//! DLL runs the real upscaler when PhotoCraft dispatches `plugin.run` for this id.
#![no_std]

use core::arch::wasm32::{memory_grow, memory_size};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const MANIFEST_SIZE: usize = 16384;
const MARKER: &[u8] = b"STEPPE-PHOTOCRAFT-MANIFEST-SLOT-V1";

#[used]
static MANIFEST: [u8; MANIFEST_SIZE] = {
    let mut a = [b' '; MANIFEST_SIZE];
    let mut i = 0;
    while i < MARKER.len() {
        a[i] = MARKER[i];
        i += 1;
    }
    a
};

#[no_mangle]
pub extern "C" fn pc_abi_version() -> i32 {
    1
}

#[no_mangle]
pub extern "C" fn pc_manifest() -> i64 {
    let ptr = core::hint::black_box(MANIFEST.as_ptr()) as u32 as i64;
    ((MANIFEST_SIZE as i64) << 32) | ptr
}

/// One reusable block above the module's static data: the host's input and output
/// buffers may share it, since the filter never changes the pixels.
static mut BASE: usize = 0;

#[no_mangle]
pub extern "C" fn pc_alloc(n: i32) -> i32 {
    unsafe {
        if BASE == 0 {
            BASE = memory_size(0) * 65536;
        }
        let need = BASE + n.max(0) as usize;
        let have = memory_size(0) * 65536;
        if need > have && memory_grow(0, (need - have + 65535) / 65536) == usize::MAX {
            return 0;
        }
        BASE as i32
    }
}

#[no_mangle]
pub extern "C" fn pc_filter(_a: i32, _b: i32, _c: i32, _d: i32, _e: i32, _f: i32, _g: i32, _h: i32) -> i32 {
    0
}
