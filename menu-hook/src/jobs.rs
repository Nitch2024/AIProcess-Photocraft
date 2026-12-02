//! Shows Steppe progress in PhotoCraft's status bar (where "Opened portrait.png" appears).
//!
//! The status bar text is a Rust `String` inside PhotoCraft's App struct. scan.rs
//! finds candidate offsets from code that stores "Opened {name}" messages; on the
//! first frame we keep the one that is a live String in the real App. We detour a
//! per-frame UI function (the job overlay, also found by scan.rs) only to run on the
//! UI thread with the App pointer, and replace that String the way PhotoCraft does:
//! free the old one on the process heap and store a new heap-allocated one.

use std::ffi::c_void;

pub type FrameFn = unsafe extern "win64" fn(*mut u8, *mut c_void) -> usize;
static mut FRAME_ORIG: usize = 0;
static mut CANDIDATES: Vec<(usize, usize)> = Vec::new();
/// (status String offset, flag offset) once chosen.
static mut CHOSEN: Option<(usize, usize)> = None;
static mut DISABLED: bool = false;
/// The text we last wrote, to avoid reallocating every frame.
static mut LAST: String = String::new();


#[link(name = "kernel32")]
extern "system" {
    fn GetProcessHeap() -> *mut c_void;
    fn HeapAlloc(h: *mut c_void, f: u32, n: usize) -> *mut u8;
    fn HeapFree(h: *mut c_void, f: u32, p: *mut c_void) -> i32;
}

pub unsafe fn install(frame_fn: usize, candidates: Vec<(usize, usize)>) -> Result<(), String> {
    CANDIDATES = candidates;
    FRAME_ORIG = crate::detour(frame_fn, frame_hook as usize)?;
    Ok(())
}

/// Copies `len` bytes at `addr` out of PhotoCraft's memory, or None if any of it can't
/// be read. Speculative reads (candidate fields, pointers found by scanning) must use
/// this: other PhotoCraft threads can free memory between any check and a plain read,
/// and ReadProcessMemory fails cleanly where a dereference would crash the app.
pub(crate) fn read_bytes(addr: usize, len: usize) -> Option<Vec<u8>> {
    #[link(name = "kernel32")]
    extern "system" {
        fn ReadProcessMemory(p: *mut c_void, base: *const c_void, buf: *mut c_void, n: usize, read: *mut usize) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
    }
    if addr < 0x10000 || addr.checked_add(len).is_none() {
        return None;
    }
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const c_void, buf.as_mut_ptr() as *mut c_void, len, &mut got) };
    (ok != 0 && got == len).then_some(buf)
}

/// Three machine words at `addr` (a Rust String/Vec header: cap, ptr, len).
pub(crate) fn read_header(addr: usize) -> Option<(usize, usize, usize)> {
    let b = read_bytes(addr, 24)?;
    let w = |i: usize| usize::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    Some((w(0), w(1), w(2)))
}


/// The text of a live Rust String { cap, ptr, len } at `field`, copied out; None if it
/// doesn't look like one or can't be read.
pub(crate) fn string_at(field: usize) -> Option<Vec<u8>> {
    let (cap, ptr, len) = read_header(field)?;
    if len > cap || len > 1 << 16 || cap > 1 << 20 {
        return None;
    }
    if cap == 0 {
        // empty String: dangling, non-null pointer
        return if ptr != 0 { Some(Vec::new()) } else { None };
    }
    let b = read_bytes(ptr, len)?;
    std::str::from_utf8(&b).is_ok().then_some(b)
}

/// Messages PhotoCraft itself puts in the status bar; seeing one in a candidate
/// field proves it is the status text.
const KNOWN_STATUS: [&str; 3] = ["Opened ", "Saved ", "Closed "];

enum Choice {
    Found((usize, usize)),
    /// More than one field could be it; look again on a later frame.
    Undecided(usize),
    Failed(String),
}

/// Keeps the candidates that are a live String with a 0/1 flag in this App. If several
/// qualify (another field can look like a String by chance), one holding a known
/// PhotoCraft status message wins; otherwise the caller asks again later.
unsafe fn choose(app: *mut u8, log_it: bool) -> Choice {
    let cands = &*std::ptr::addr_of!(CANDIDATES);
    let mut ok = Vec::new();
    let mut proven = Vec::new();
    for &(off, flag) in cands {
        let s = string_at(app as usize + off);
        let f = read_bytes(app as usize + flag, 1).map(|b| b[0]);
        if log_it {
            crate::log(&format!(
                "status candidate app+{off:#x}/flag +{flag:#x}: string {:?}, flag {f:?}",
                s.as_ref().map(|b| String::from_utf8_lossy(b).into_owned())
            ));
        }
        if s.is_some() && matches!(f, Some(0 | 1)) && !ok.iter().any(|&(o, _)| o == off) {
            ok.push((off, flag));
            let text = String::from_utf8_lossy(s.as_ref().unwrap());
            if KNOWN_STATUS.iter().any(|k| text.starts_with(k)) {
                proven.push((off, flag));
            }
        }
    }
    match (ok.len(), proven.len()) {
        (_, 1) => Choice::Found(proven[0]),
        (1, 0) => Choice::Found(ok[0]),
        (0, _) => Choice::Failed("no candidate holds the status text".into()),
        (n, _) => Choice::Undecided(n),
    }
}

/// Frames to keep looking while undecided (a few minutes of normal use; PhotoCraft
/// reports "Opened …"/"Saved …" often, and the first upscale export does too).
const DECIDE_FRAMES: u32 = 20_000;
static mut UNDECIDED_FRAMES: u32 = 0;

unsafe fn set_status(app: *mut u8, (off, flag): (usize, usize), text: &str) -> Result<(), ()> {
    let field = app as usize + off;
    // The status field itself is part of the App (confirmed by `choose`); only its
    // contents are checked through safe copies before we free and replace them.
    let cur = string_at(field).ok_or(())?;
    if cur == text.as_bytes() {
        return Ok(());
    }
    let (cap, ptr, _) = read_header(field).ok_or(())?;
    let s = field as *mut usize;
    let new = if text.is_empty() { 1 as *mut u8 } else { HeapAlloc(GetProcessHeap(), 0, text.len()) };
    if new.is_null() {
        return Ok(());
    }
    std::ptr::copy_nonoverlapping(text.as_ptr(), new, text.len());
    if cap != 0 {
        HeapFree(GetProcessHeap(), 0, ptr as *mut c_void);
    }
    *s = text.len();
    *s.add(1) = new as usize;
    *s.add(2) = text.len();
    *app.add(flag) = 0;
    Ok(())
}

const NO_STATUS: &str =
    "Upscale progress can't be shown in the status bar.\nThe Filter > AI Upscale menu works, and progress still shows on the taskbar button.";

unsafe extern "win64" fn frame_hook(app: *mut u8, ctx: *mut c_void) -> usize {
    crate::progress::frame_drawn();
    crate::plugins::note_ui_thread();
    if !app.is_null() {
        crate::recent::on_frame(app);
    }
    if !DISABLED && !app.is_null() {
        if CHOSEN.is_none() {
            match choose(app, UNDECIDED_FRAMES == 0) {
                Choice::Found(c) => {
                    crate::log(&format!("status bar text: app+{:#x} (flag +{:#x})", c.0, c.1));
                    CHOSEN = Some(c);
                }
                Choice::Undecided(n) => {
                    if UNDECIDED_FRAMES == 0 {
                        crate::log(&format!("status bar text: {n} candidates for now; waiting for a PhotoCraft status message"));
                    }
                    UNDECIDED_FRAMES += 1;
                    if UNDECIDED_FRAMES > DECIDE_FRAMES {
                        DISABLED = true;
                        crate::notify(NO_STATUS, &format!("{n} fields could be the status text"));
                    }
                }
                Choice::Failed(e) => {
                    DISABLED = true;
                    crate::notify(NO_STATUS, &e);
                }
            }
        }
        if let (Some(c), Some((text, hold))) = (CHOSEN, crate::progress::status_text()) {
            let last = &mut *std::ptr::addr_of_mut!(LAST);
            // While running and briefly after, re-apply every frame (a no-op when the
            // status already says it) so PhotoCraft's own "Opened …" can't replace it.
            // After that, only write when our text changes, so PhotoCraft's later
            // messages stay visible.
            if hold || *last != text {
                if set_status(app, c, &text).is_err() {
                    DISABLED = true;
                    crate::notify(NO_STATUS, &format!("the status text at app+{:#x} no longer looks like text", c.0));
                }
                *last = text;
            }
        }
    }
    let orig: FrameFn = std::mem::transmute(FRAME_ORIG);
    orig(app, ctx)
}
