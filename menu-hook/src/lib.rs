//! steppe_menu.dll: adds "Filter > AI Upscale" items to PhotoCraft's menu bar and shows
//! upscale progress in its status bar.
//!
//! PhotoCraft builds its menus from an engine command registry. Each crate
//! contributes a `Vec<CommandDesc>` through a builder function. We detour the
//! plug-in crate's builder, let it run, then append our own descriptors. The
//! aggregator memcpy's every descriptor into the master registry and HeapFree's
//! the returned buffer.
//!
//! Nothing is hard-coded: scan.rs finds the functions and offsets at load time,
//! and the command-record layout is checked against PhotoCraft's own entries
//! before we add ours. If something can't be found or doesn't check out, the
//! affected feature is skipped and a message box says so; PhotoCraft runs normally.

#![allow(non_snake_case)]
use std::ffi::c_void;
use std::io::Write;
use std::path::PathBuf;

mod dxgi_proxy;
mod control;
mod filters;
mod jobs;
mod progress;
mod pcvalue;
mod plugins;
mod recent;
mod scan;
mod upscale;

// ---------------------------------------------------------------- layouts

#[repr(C)]
#[derive(Clone, Copy)]
struct RStr {
    ptr: *const u8,
    len: usize,
}
unsafe impl Sync for RStr {}
const fn s(x: &'static str) -> RStr {
    RStr { ptr: x.as_ptr(), len: x.len() }
}
impl RStr {
    /// The string, if it looks like a valid &str (used to validate layouts).
    unsafe fn get(&self) -> Option<&'static str> {
        if self.len > 4096 || (self.len > 0 && (self.ptr as usize) < 0x10000) {
            return None;
        }
        std::str::from_utf8(std::slice::from_raw_parts(self.ptr, self.len)).ok()
    }
}

type ValidateFn = unsafe extern "win64" fn(*mut u8) -> *mut u8;
type HandlerFn = unsafe extern "win64" fn(*mut u8, *mut c_void, *const u8) -> *mut u8;

/// One entry of the engine command registry (0x68 bytes in the build this was
/// written against; checked at runtime in `registry_layout_ok`).
#[repr(C)]
struct CommandDesc {
    id: RStr,              // +0x00 "filter.blur.average"
    label: RStr,           // +0x10 "Average"
    menu_path: RStr,       // +0x20 &[&str], e.g. ["Filter","Blur"]; empty = not in menus
    params_doc: RStr,      // +0x30 "{}"
    validate: ValidateFn,  // +0x40 parameter validator
    handler: HandlerFn,    // +0x48 handler(out: *Result<Value>, ctx, params: &Value)
    extra: [u64; 2],       // +0x50 Option<..> = None
    modifies_doc: u8,      // +0x60 true for filters that edit pixels
    _pad: [u8; 7],
}
const _: () = assert!(std::mem::size_of::<CommandDesc>() == 0x68);

#[repr(C)]
struct RVec {
    cap: usize,
    ptr: *mut CommandDesc,
    len: usize,
}

// ---------------------------------------------------------------- Win32

#[link(name = "kernel32")]
extern "system" {
    fn DisableThreadLibraryCalls(h: *mut c_void) -> i32;
    fn GetModuleHandleW(name: *const u16) -> *mut u8;
    fn GetModuleHandleExW(flags: u32, addr: *const c_void, out: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(m: *mut c_void, buf: *mut u16, n: u32) -> u32;
    fn VirtualProtect(a: *mut c_void, n: usize, prot: u32, old: *mut u32) -> i32;
    fn VirtualAlloc(a: *mut c_void, n: usize, ty: u32, prot: u32) -> *mut u8;
    fn FlushInstructionCache(p: *mut c_void, a: *const c_void, n: usize) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
}
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(h: *mut c_void, text: *const u16, caption: *const u16, ty: u32) -> i32;
}
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const MEM_COMMIT_RESERVE: u32 = 0x3000;

// ---------------------------------------------------------------- state

static mut EXE_BASE: usize = 0;
static mut REGISTRY_ORIG: usize = 0;
static mut PC_ALLOC: usize = 0;

/// Allocates with PhotoCraft's own allocator, for memory PhotoCraft will own and free.
/// Never free PhotoCraft's memory ourselves: with no matching free found, buffers we
/// replace are left allocated (a few small ones per session).
pub(crate) unsafe fn pc_alloc(size: usize, align: usize) -> *mut u8 {
    if PC_ALLOC == 0 || size == 0 {
        return std::ptr::null_mut();
    }
    let f: unsafe extern "win64" fn(usize, usize) -> *mut u8 = std::mem::transmute(PC_ALLOC);
    f(size, align)
}
static mut SELF_DIR: Option<PathBuf> = None;

pub(crate) fn log(msg: &str) {
    let dir = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("PhotoCraftSteppe");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("menu-hook.log")) {
        let _ = writeln!(f, "{msg}");
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Logs `detail` and tells the user, once PhotoCraft's window is up.
pub(crate) fn notify(summary: &str, detail: &str) {
    log(&format!("steppe_menu: {summary} ({detail})"));
    let text = format!(
        "{summary}\n\nThis version of PhotoCraft differs too much from the one the Steppe plug-in was made for ({detail}).\n\n\
         PhotoCraft works normally. Details: %LOCALAPPDATA%\\PhotoCraftSteppe\\menu-hook.log"
    );
    message_when_ready(text, 0x30);
}

/// Message box over PhotoCraft's window once it exists (DllMain runs before it does).
pub(crate) fn message_when_ready(text: String, icon: u32) {
    std::thread::spawn(move || {
        // DllMain runs before PhotoCraft creates its window; wait for it (max ~60 s).
        let mut owner = std::ptr::null_mut();
        for _ in 0..240 {
            owner = progress::main_window();
            if !owner.is_null() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        unsafe { MessageBoxW(owner, wide(&text).as_ptr(), wide("AI Upscale for PhotoCraft").as_ptr(), icon) };
    });
}

// ---------------------------------------------------------------- our commands

/// The menu all entries go in: Filter > AI Upscale.
static FILTER_STEPPE: [RStr; 2] = [s("Filter"), s("AI Upscale")];

/// The &[&str] menu path for a filter: Filter > Steppe, plus its optional submenu.
/// Built once per filter at startup and kept for the life of the process.
fn menu_path_for(f: &'static filters::Filter) -> RStr {
    match &f.submenu {
        None => RStr { ptr: FILTER_STEPPE.as_ptr() as *const u8, len: FILTER_STEPPE.len() },
        Some(sub) => {
            let path: &'static [RStr] = Box::leak(Box::new([FILTER_STEPPE[0], FILTER_STEPPE[1], RStr { ptr: sub.as_ptr(), len: sub.len() }]));
            RStr { ptr: path.as_ptr() as *const u8, len: path.len() }
        }
    }
}

/// Message box over PhotoCraft's window, without blocking the UI thread.
pub(crate) fn show_message(text: &str, icon: u32) {
    let text = text.to_string();
    std::thread::spawn(move || unsafe {
        MessageBoxW(progress::main_window(), wide(&text).as_ptr(), wide("AI Upscale for PhotoCraft").as_ptr(), icon);
    });
}

/// Writes Ok(serde_json::Value::Null).
unsafe fn ok_null(out: *mut u8) -> *mut u8 {
    *(out as *mut i64) = -1;
    *out.add(8) = 0;
    out
}

// A command record carries a plain function pointer and no context, so each filter
// slot gets its own handler; slot i runs filters::all()[i].
macro_rules! filter_handlers {
    ($($i:literal)*) => {
        const FILTER_HANDLERS: [HandlerFn; filters::MAX_FILTERS] = [$({
            unsafe extern "win64" fn h(out: *mut u8, _ctx: *mut c_void, _p: *const u8) -> *mut u8 {
                plugins::open_dialog($i);
                ok_null(out)
            }
            h
        }),*];
    };
}
filter_handlers!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31
                32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63);

/// One Filter > Steppe command per filter file (filters.rs). The strings live in the
/// loaded filter list for the life of the process.
unsafe fn our_commands(validate: ValidateFn) -> Vec<CommandDesc> {
    filters::all()
        .iter()
        .enumerate()
        .map(|(i, f)| CommandDesc {
            id: RStr { ptr: f.id.as_ptr(), len: f.id.len() },
            label: RStr { ptr: f.menu_label.as_ptr(), len: f.menu_label.len() },
            menu_path: menu_path_for(f),
            params_doc: s("{}"),
            validate,
            handler: FILTER_HANDLERS[i],
            extra: [0; 2],
            modifies_doc: 0, // the document is edited through automation, not by this command
            _pad: [0; 7],
        })
        .collect()
}


// ---------------------------------------------------------------- the registry detour

/// Checks PhotoCraft's own plug-in commands decode with our CommandDesc layout:
/// every id is a "plugin.*" string, "plugin.list" (no parameters) is there to lend
/// us its parameter validator, and "plugin.install" sits in Filter > Plug-ins.
/// Returns plugin.list's validator.
unsafe fn registry_layout_ok(v: &RVec) -> Result<ValidateFn, String> {
    if v.ptr.is_null() || v.len == 0 || v.len > 64 || v.cap < v.len {
        return Err(format!("unexpected command list (len {}, cap {})", v.len, v.cap));
    }
    let entries = std::slice::from_raw_parts(v.ptr, v.len);
    let mut validate = None;
    let mut install_ok = false;
    for e in entries {
        let id = e.id.get().ok_or("unreadable command id")?;
        if !id.starts_with("plugin.") || e.label.get().is_none() {
            return Err(format!("command record layout changed (read id {id:?})"));
        }
        if id == "plugin.list" {
            validate = Some(e.validate);
        }

        if id == "plugin.install" && e.menu_path.len == 2 {
            let p = std::slice::from_raw_parts(e.menu_path.ptr as *const RStr, 2);
            install_ok = p[0].get() == Some("Filter") && p[1].get() == Some("Plug-ins");
        }
    }
    if !install_ok {
        return Err("menu path layout changed (Filter > Plug-ins not found)".into());
    }
    validate.ok_or_else(|| "plugin.list command not found".to_string())
}

unsafe extern "win64" fn plugin_registry_hook(out: *mut RVec) -> *mut RVec {
    let orig: unsafe extern "win64" fn(*mut RVec) -> *mut RVec = std::mem::transmute(REGISTRY_ORIG);
    orig(out);
    let v = &mut *out;
    let validate = match registry_layout_ok(v) {
        Ok(f) => f,
        Err(e) => {
            notify("The Filter > AI Upscale menu could not be added.", &e);
            return out;
        }
    };
    let extra = our_commands(validate);
    let n = v.len + extra.len();
    let buf = pc_alloc(n * std::mem::size_of::<CommandDesc>(), 8) as *mut CommandDesc;
    if buf.is_null() {
        return out;
    }
    std::ptr::copy_nonoverlapping(v.ptr, buf, v.len);
    std::ptr::copy_nonoverlapping(extra.as_ptr(), buf.add(v.len), extra.len());
    std::mem::forget(extra);
    // plugin.run: our dialogs' OK runs it with one of our ids (plugins.rs).
    for e in std::slice::from_raw_parts_mut(buf, v.len) {
        if e.id.get() == Some("plugin.run") {
            plugins::hook_plugin_run(&mut e.handler);
        }
    }
    // The old buffer (PhotoCraft's) is left allocated: see pc_alloc.
    v.ptr = buf;
    v.cap = n;
    v.len = n;
    log(&format!("registry hook: plug-in registry now has {n} commands"));
    out
}

// ---------------------------------------------------------------- detours

/// Detours the function at `rva`: relocates its first whole instructions (>= 14
/// bytes, only position-independent ones) into a trampoline and jumps to `hook`.
/// Returns the trampoline, which runs the original function.
pub(crate) unsafe fn detour(rva: usize, hook: usize) -> Result<usize, String> {
    let target = (EXE_BASE + rva) as *mut u8;
    let n = scan::prologue_len(std::slice::from_raw_parts(target, 32))
        .ok_or_else(|| format!("function at {rva:#x} starts with code we can't relocate"))?;
    let tramp = VirtualAlloc(std::ptr::null_mut(), 64, MEM_COMMIT_RESERVE, PAGE_EXECUTE_READWRITE);
    if tramp.is_null() {
        return Err("VirtualAlloc failed".into());
    }
    std::ptr::copy_nonoverlapping(target, tramp, n);
    write_abs_jmp(tramp.add(n), target as usize + n);
    let mut old = 0u32;
    if VirtualProtect(target as *mut c_void, n, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
        return Err("VirtualProtect failed".into());
    }
    write_abs_jmp(target, hook);
    for i in 14..n {
        *target.add(i) = 0xcc; // never executed: the jmp covers the start
    }
    VirtualProtect(target as *mut c_void, n, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), target as *const c_void, n);
    Ok(tramp as usize)
}

/// FF 25 00 00 00 00 <abs64>  (14 bytes)
unsafe fn write_abs_jmp(at: *mut u8, dest: usize) {
    let code: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];
    std::ptr::copy_nonoverlapping(code.as_ptr(), at, 6);
    std::ptr::write_unaligned(at.add(6) as *mut u64, dest as u64);
}

/// Claims "the Steppe hooks are installed in this process". Copies of this DLL can be
/// loaded twice (as dxgi.dll, and injected by an older launcher); only the first may hook.
unsafe fn claim_process() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(sa: *mut c_void, owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
    }
    let name = wide(&format!(r"Local\photocraft-steppe-hooked-{}", std::process::id()));
    let h = CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr());
    // ERROR_ALREADY_EXISTS (183): another copy got here first. The handle is kept open
    // on purpose for the life of the process.
    !h.is_null() && GetLastError() != 183
}

/// Is this the PhotoCraft app itself? As dxgi.dll the DLL is also loaded by other
/// programs in that folder (photocraft-cli.exe); there it only forwards DXGI calls.
fn in_photocraft_app() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("photocraft.exe")))
        .unwrap_or(false)
}

unsafe fn install() {
    if !in_photocraft_app() {
        return;
    }
    if !claim_process() {
        log("steppe_menu: another copy is already active in this process; this one stays idle");
        return;
    }
    control::prepare();
    upscale::remove_stale_temp_files();
    let problems = filters::load((*std::ptr::addr_of!(SELF_DIR)).as_deref());
    if !problems.is_empty() {
        log(&format!("filters: {}", problems.join("; ")));
        message_when_ready(
            format!("Some AI Upscale entries could not be loaded and are not in the menu:\n\n{}", problems.join("\n")),
            0x30,
        );
    }
    EXE_BASE = GetModuleHandleW(std::ptr::null()) as usize;
    let t0 = std::time::Instant::now();
    let found = scan::Image::current(EXE_BASE).and_then(|img| scan::locate(&img));
    let found = match found {
        Ok(f) => f,
        Err(e) => return notify("The AI Upscale plug-in could not be loaded.", &e),
    };
    log(&format!(
        "scan ({} ms): alloc {:#x}, plug-in commands at {:#x}, frame fn {:?}, status {:?}",
        t0.elapsed().as_millis(),
        found.alloc_fn,
        found.registry_fn,
        found.frame_fn.map(|r| format!("{r:#x}")),
        found.status.as_ref().map(|v| v.iter().map(|(a, b)| format!("app+{a:#x}/+{b:#x}")).collect::<Vec<_>>())
    ));
    PC_ALLOC = EXE_BASE + found.alloc_fn;
    match detour(found.registry_fn, plugin_registry_hook as usize) {
        Ok(t) => REGISTRY_ORIG = t,
        Err(e) => return notify("The AI Upscale plug-in could not be loaded.", &e),
    }

    if std::env::var_os("STEPPE_NO_DIALOGS").is_none() {
        plugins::install_all_later();
    }
    let status = match (found.frame_fn, found.status) {
        (Some(f), Some(s)) => jobs::install(f, s),
        _ => Err(found.status_problem.unwrap_or_default()),
    };
    match status {
        Ok(()) => log("steppe_menu: menu and status bar hooks installed"),
        Err(e) => notify(
            "Upscale progress can't be shown in the status bar.\nThe Filter > AI Upscale menu works, and progress still shows on the taskbar button.",
            &e,
        ),
    }
}

unsafe fn self_dir() -> Option<PathBuf> {
    let mut h: *mut c_void = std::ptr::null_mut();
    // FROM_ADDRESS | UNCHANGED_REFCOUNT
    if GetModuleHandleExW(0x4 | 0x2, self_dir as *const c_void, &mut h) == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let n = GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32) as usize;
    let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    p.parent().map(|d| d.to_path_buf())
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(h: *mut c_void, reason: u32, _r: *mut c_void) -> i32 {
    if reason == 1 {
        dxgi_proxy::set_self_module(h);
        DisableThreadLibraryCalls(h);
        SELF_DIR = self_dir();
        install();
    }
    if reason == 0 {
        // PhotoCraft is exiting: remove the control token file we created for it.
        control::remove_own_token();
    }
    1
}

