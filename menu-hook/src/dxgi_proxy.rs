//! Transparent `dxgi.dll` proxy for all 20 exports of Windows `System32\dxgi.dll`.
//!
//! Loads the real `dxgi.dll` lazily by full system path (never inside `DllMain`
//! and never via a static `dxgi` import, which would resolve back to this DLL).

use core::arch::global_asm;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;

const EXPORT_COUNT: usize = 20;
const EXPORT_NAMES: [&[u8]; EXPORT_COUNT] = [
    b"ApplyCompatResolutionQuirking\0",
    b"CompatString\0",
    b"CompatValue\0",
    b"DXGIDumpJournal\0",
    b"PIXBeginCapture\0",
    b"PIXEndCapture\0",
    b"PIXGetCaptureState\0",
    b"SetAppCompatStringPointer\0",
    b"UpdateHMDEmulationStatus\0",
    b"CreateDXGIFactory\0",
    b"CreateDXGIFactory1\0",
    b"CreateDXGIFactory2\0",
    b"DXGID3D10CreateDevice\0",
    b"DXGID3D10CreateLayeredDevice\0",
    b"DXGID3D10GetLayeredDeviceSize\0",
    b"DXGID3D10RegisterLayers\0",
    b"DXGIDeclareAdapterRemovalSupport\0",
    b"DXGIDisableVBlankVirtualization\0",
    b"DXGIGetDebugInterface1\0",
    b"DXGIReportAdapterConfiguration\0",
];

static DXGI_PROCS: [AtomicUsize; EXPORT_COUNT] = [const { AtomicUsize::new(0) }; EXPORT_COUNT];

static INIT_REAL_DXGI: Once = Once::new();
static SELF_MODULE: AtomicUsize = AtomicUsize::new(0);

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(flags: u32, addr: *const c_void, out: *mut *mut c_void) -> i32;
    fn GetProcAddress(m: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetSystemDirectoryW(buf: *mut u16, n: u32) -> u32;
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
}

pub fn set_self_module(h: *mut c_void) {
    SELF_MODULE.store(h as usize, Ordering::Release);
}

unsafe fn self_module_handle() -> *mut c_void {
    let cached = SELF_MODULE.load(Ordering::Acquire);
    if cached != 0 {
        return cached as *mut c_void;
    }
    let mut h: *mut c_void = std::ptr::null_mut();
    // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS (0x4) | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT (0x2)
    if GetModuleHandleExW(0x6, self_module_handle as *const c_void, &mut h) != 0 && !h.is_null() {
        SELF_MODULE.store(h as usize, Ordering::Release);
    }
    h
}

unsafe fn load_real_dxgi() -> *mut c_void {
    let self_h = self_module_handle();

    let mut buf = [0u16; 1024];
    let n = GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) as usize;
    if n > 0 && n < buf.len() {
        let mut path = Vec::with_capacity(n + 10);
        path.extend_from_slice(&buf[..n]);
        if !path.ends_with(&[b'\\' as u16]) {
            path.push(b'\\' as u16);
        }
        path.extend("dxgi.dll\0".encode_utf16());
        let h = LoadLibraryW(path.as_ptr());
        if !h.is_null() && h != self_h {
            return h;
        }
    }

    let name: Vec<u16> = "dxgi.dll\0".encode_utf16().collect();
    let h = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if !h.is_null() && h != self_h {
        return h;
    }

    crate::log("dxgi proxy: could not load System32\\dxgi.dll");
    std::ptr::null_mut()
}

fn ensure_real_dxgi_loaded() {
    INIT_REAL_DXGI.call_once(|| unsafe {
        let real = load_real_dxgi();
        if real.is_null() {
            return;
        }
        for (i, &name) in EXPORT_NAMES.iter().enumerate() {
            let addr = GetProcAddress(real, name.as_ptr()) as usize;
            DXGI_PROCS[i].store(addr, Ordering::Release);
        }
    });
}

unsafe extern "C" fn steppe_dxgi_resolve(index: usize) -> usize {
    ensure_real_dxgi_loaded();
    if index < EXPORT_COUNT {
        DXGI_PROCS[index].load(Ordering::Acquire)
    } else {
        0
    }
}

#[cfg(target_arch = "x86_64")]
global_asm!(
    // Export all 20 standard System32\dxgi.dll symbols with matching ordinals.
    r#".section .drectve,"yn""#,
    r#".ascii " /EXPORT:ApplyCompatResolutionQuirking=steppe_dxgi_thunk_0,@1""#,
    r#".ascii " /EXPORT:CompatString=steppe_dxgi_thunk_1,@2""#,
    r#".ascii " /EXPORT:CompatValue=steppe_dxgi_thunk_2,@3""#,
    r#".ascii " /EXPORT:DXGIDumpJournal=steppe_dxgi_thunk_3,@4""#,
    r#".ascii " /EXPORT:PIXBeginCapture=steppe_dxgi_thunk_4,@5""#,
    r#".ascii " /EXPORT:PIXEndCapture=steppe_dxgi_thunk_5,@6""#,
    r#".ascii " /EXPORT:PIXGetCaptureState=steppe_dxgi_thunk_6,@7""#,
    r#".ascii " /EXPORT:SetAppCompatStringPointer=steppe_dxgi_thunk_7,@8""#,
    r#".ascii " /EXPORT:UpdateHMDEmulationStatus=steppe_dxgi_thunk_8,@9""#,
    r#".ascii " /EXPORT:CreateDXGIFactory=steppe_dxgi_thunk_9,@10""#,
    r#".ascii " /EXPORT:CreateDXGIFactory1=steppe_dxgi_thunk_10,@11""#,
    r#".ascii " /EXPORT:CreateDXGIFactory2=steppe_dxgi_thunk_11,@12""#,
    r#".ascii " /EXPORT:DXGID3D10CreateDevice=steppe_dxgi_thunk_12,@13""#,
    r#".ascii " /EXPORT:DXGID3D10CreateLayeredDevice=steppe_dxgi_thunk_13,@14""#,
    r#".ascii " /EXPORT:DXGID3D10GetLayeredDeviceSize=steppe_dxgi_thunk_14,@15""#,
    r#".ascii " /EXPORT:DXGID3D10RegisterLayers=steppe_dxgi_thunk_15,@16""#,
    r#".ascii " /EXPORT:DXGIDeclareAdapterRemovalSupport=steppe_dxgi_thunk_16,@17""#,
    r#".ascii " /EXPORT:DXGIDisableVBlankVirtualization=steppe_dxgi_thunk_17,@18""#,
    r#".ascii " /EXPORT:DXGIGetDebugInterface1=steppe_dxgi_thunk_18,@19""#,
    r#".ascii " /EXPORT:DXGIReportAdapterConfiguration=steppe_dxgi_thunk_19,@20 ""#,
    ".text",
    ".p2align 4",
    "steppe_dxgi_thunk_slow:",
    "sub rsp, 0x88",
    "mov qword ptr [rsp + 0x20], rcx",
    "mov qword ptr [rsp + 0x28], rdx",
    "mov qword ptr [rsp + 0x30], r8",
    "mov qword ptr [rsp + 0x38], r9",
    "movaps xmmword ptr [rsp + 0x40], xmm0",
    "movaps xmmword ptr [rsp + 0x50], xmm1",
    "movaps xmmword ptr [rsp + 0x60], xmm2",
    "movaps xmmword ptr [rsp + 0x70], xmm3",
    "mov ecx, eax",
    "call {resolve}",
    "movaps xmm3, xmmword ptr [rsp + 0x70]",
    "movaps xmm2, xmmword ptr [rsp + 0x60]",
    "movaps xmm1, xmmword ptr [rsp + 0x50]",
    "movaps xmm0, xmmword ptr [rsp + 0x40]",
    "mov r9, qword ptr [rsp + 0x38]",
    "mov r8, qword ptr [rsp + 0x30]",
    "mov rdx, qword ptr [rsp + 0x28]",
    "mov rcx, qword ptr [rsp + 0x20]",
    "add rsp, 0x88",
    "test rax, rax",
    "jz 9f",
    "jmp rax",
    "9:",
    "mov eax, 0x80004001", // E_NOTIMPL
    "ret",
    ".macro DXGI_THUNK idx",
    ".p2align 4",
    ".globl steppe_dxgi_thunk_\\idx",
    "steppe_dxgi_thunk_\\idx:",
    "lea rax, [rip + {procs}]",
    "mov rax, qword ptr [rax + \\idx * 8]",
    "test rax, rax",
    "jz 1f",
    "jmp rax",
    "1:",
    "mov eax, \\idx",
    "jmp steppe_dxgi_thunk_slow",
    ".endm",
    "DXGI_THUNK 0",
    "DXGI_THUNK 1",
    "DXGI_THUNK 2",
    "DXGI_THUNK 3",
    "DXGI_THUNK 4",
    "DXGI_THUNK 5",
    "DXGI_THUNK 6",
    "DXGI_THUNK 7",
    "DXGI_THUNK 8",
    "DXGI_THUNK 9",
    "DXGI_THUNK 10",
    "DXGI_THUNK 11",
    "DXGI_THUNK 12",
    "DXGI_THUNK 13",
    "DXGI_THUNK 14",
    "DXGI_THUNK 15",
    "DXGI_THUNK 16",
    "DXGI_THUNK 17",
    "DXGI_THUNK 18",
    "DXGI_THUNK 19",
    procs = sym DXGI_PROCS,
    resolve = sym steppe_dxgi_resolve,
);
