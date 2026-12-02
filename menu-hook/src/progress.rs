//! Progress state for the Steppe upscale (upscale.rs), as lines:
//!   begin <title>
//!   progress <permille 0..1000> <status text>
//!   error <message>
//!   end <outcome>
//! The state is written into PhotoCraft's status bar (see jobs.rs) and mirrored on
//! PhotoCraft's taskbar button. Cancel sets a flag the upscale thread polls.

use std::ffi::c_void;
use std::sync::Mutex;
use std::time::Instant;

type HWND = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct RECT {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(cb: unsafe extern "system" fn(HWND, isize) -> i32, l: isize) -> i32;
    fn GetWindowThreadProcessId(h: HWND, pid: *mut u32) -> u32;
    fn IsWindowVisible(h: HWND) -> i32;
    fn GetWindow(h: HWND, cmd: u32) -> HWND;
    fn GetWindowRect(h: HWND, r: *mut RECT) -> i32;
    fn InvalidateRect(h: HWND, r: *const RECT, erase: i32) -> i32;
    fn MessageBoxW(h: HWND, text: *const u16, caption: *const u16, ty: u32) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcessId() -> u32;
}
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(r: *mut c_void, f: u32) -> i32;
    fn CoCreateInstance(clsid: *const [u8; 16], outer: *mut c_void, ctx: u32, iid: *const [u8; 16], out: *mut *mut c_void) -> i32;
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct State {
    running: bool,
    title: String,
    text: String,
    permille: u32,
    started: Option<Instant>,
    /// Shown after the run ends ("… done (39.9 s)"), and when the run ended.
    final_text: Option<String>,
    ended: Option<Instant>,
}
static STATE: Mutex<State> = Mutex::new(State {
    running: false, title: String::new(), text: String::new(), permille: 0, started: None, final_text: None, ended: None,
});

/// After the end, our final line keeps winning over PhotoCraft's own messages (the
/// bridge's last steps make PhotoCraft report "Opened …" late) for at least this long
/// AND this many drawn frames. PhotoCraft draws nothing while its window is covered,
/// so a time limit alone could run out before anyone sees the window.
const FINAL_HOLD: std::time::Duration = std::time::Duration::from_secs(3);
const FINAL_HOLD_FRAMES: u32 = 30;
static FRAMES_SINCE_END: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Called by the frame hook each time PhotoCraft draws.
pub fn frame_drawn() {
    FRAMES_SINCE_END.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Status bar text, and whether it must be (re)applied even if PhotoCraft wrote
/// something else since: live progress while running, then the final result line.
pub fn status_text() -> Option<(String, bool)> {
    let s = STATE.lock().ok()?;
    if s.running {
        Some((format!("{} \u{2014} {}% \u{b7} {}", s.title, s.permille / 10, s.text), true))
    } else {
        let frames = FRAMES_SINCE_END.load(std::sync::atomic::Ordering::Relaxed);
        let hold = s.ended.map(|t| t.elapsed() < FINAL_HOLD).unwrap_or(false) || (s.ended.is_some() && frames < FINAL_HOLD_FRAMES);
        s.final_text.clone().map(|t| (t, hold))
    }
}

pub fn running() -> bool {
    STATE.lock().map(|s| s.running).unwrap_or(false)
}

static mut MAIN_WINDOW: usize = 0;

/// Makes winit/egui draw another frame (PhotoCraft only repaints on input or animation).
pub fn request_repaint() {
    let h = main_window();
    if !h.is_null() {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

/// Applies one progress line. The taskbar is only touched from the upscale thread
/// (COM multithreaded apartment), never from PhotoCraft's UI thread.
pub fn handle_line(line: &str) {
    let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
    match cmd {
        "begin" => {
            // Runs on PhotoCraft's UI thread (the menu click): no taskbar call here.
            let mut s = STATE.lock().unwrap();
            s.running = true;
            s.title = rest.to_string();
            s.text = "Starting…".into();
            s.permille = 0;
            s.started = Some(Instant::now());
            s.final_text = None;
        }
        "progress" => {
            let (p, text) = rest.split_once(' ').unwrap_or((rest, ""));
            let p = p.parse::<u32>().unwrap_or(0).min(1000);
            let mut s = STATE.lock().unwrap();
            s.permille = p;
            s.text = text.to_string();
            drop(s);
            taskbar(2, p);
        }
        "error" => {
            let title = STATE.lock().unwrap().title.clone();
            let p = STATE.lock().unwrap().permille.max(1);
            let first = rest.split("\\n").next().unwrap_or("").to_string();
            finish(Some(format!("{title} \u{2014} failed: {first}")));
            taskbar(4, p);
            let msg = rest.replace("\\n", "\n");
            // Own thread: the pipe thread must keep serving.
            std::thread::spawn(move || unsafe {
                MessageBoxW(main_window(), w(&msg).as_ptr(), w(&title).as_ptr(), 0x10 /* MB_ICONERROR */);
                taskbar(0, 0);
            });
            return;
        }
        "end" => {
            let (title, secs) = {
                let s = STATE.lock().unwrap();
                (s.title.clone(), s.started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0))
            };
            let what = if rest.is_empty() { "done" } else { rest };
            finish(Some(format!("{title} \u{2014} {what} ({secs:.1} s)")));
        }
        _ => return,
    }
    request_repaint();
}

fn finish(final_text: Option<String>) {
    let was = {
        let mut s = STATE.lock().unwrap();
        if final_text.is_some() {
            s.final_text = final_text;
            s.ended = Some(Instant::now());
            FRAMES_SINCE_END.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        std::mem::replace(&mut s.running, false)
    };
    if was {
        taskbar(0, 0);
        request_repaint();
    }
}

// ---------------------------------------------------------------- PhotoCraft window + taskbar

unsafe extern "system" fn enum_cb(h: HWND, best: isize) -> i32 {
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    if pid == GetCurrentProcessId() && IsWindowVisible(h) != 0 && GetWindow(h, 4).is_null() {
        let mut r = RECT::default();
        GetWindowRect(h, &mut r);
        let area = (r.r - r.l) as i64 * (r.b - r.t) as i64;
        let best = &mut *(best as *mut (HWND, i64));
        if area > best.1 {
            *best = (h, area);
        }
    }
    1
}

pub fn main_window() -> HWND {
    unsafe {
        if MAIN_WINDOW == 0 {
            let mut best: (HWND, i64) = (std::ptr::null_mut(), 0);
            EnumWindows(enum_cb, &mut best as *mut _ as isize);
            MAIN_WINDOW = best.0 as usize;
        }
        MAIN_WINDOW as HWND
    }
}

static mut TASKBAR: *mut *const usize = std::ptr::null_mut(); // ITaskbarList3*

/// ITaskbarList3 on PhotoCraft's taskbar button. state: 0 none, 2 normal, 4 error.
fn taskbar(state: u32, permille: u32) {
    unsafe {
        let owner = main_window();
        if owner.is_null() {
            return;
        }
        if TASKBAR.is_null() {
            const CLSID_TASKBARLIST: [u8; 16] = [0x44, 0xf3, 0xfd, 0x56, 0x6d, 0xfd, 0xd0, 0x11, 0x95, 0x8a, 0x00, 0x60, 0x97, 0xc9, 0xa0, 0x90];
            const IID_ITASKBARLIST3: [u8; 16] = [0x91, 0xfb, 0x1a, 0xea, 0x28, 0x9e, 0x86, 0x4b, 0x90, 0xe9, 0x9e, 0x9f, 0x8a, 0x5e, 0xef, 0xaf];
            let mut p: *mut c_void = std::ptr::null_mut();
            if CoCreateInstance(&CLSID_TASKBARLIST, std::ptr::null_mut(), 1, &IID_ITASKBARLIST3, &mut p) < 0 {
                return;
            }
            TASKBAR = p as *mut *const usize;
            let hr_init: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(*(*TASKBAR).add(3));
            hr_init(p);
        }
        let vt = *TASKBAR;
        let set_value: unsafe extern "system" fn(*mut c_void, HWND, u64, u64) -> i32 = std::mem::transmute(*vt.add(9));
        let set_state: unsafe extern "system" fn(*mut c_void, HWND, u32) -> i32 = std::mem::transmute(*vt.add(10));
        set_state(TASKBAR as *mut c_void, owner, state);
        if state != 0 {
            set_value(TASKBAR as *mut c_void, owner, permille as u64, 1000);
        }
    }
}

/// Call first on the upscale thread: the taskbar progress (ITaskbarList3) is used
/// from there, in COM's multithreaded apartment.
pub fn init_worker_thread() {
    unsafe { CoInitializeEx(std::ptr::null_mut(), 0x0) };
}
