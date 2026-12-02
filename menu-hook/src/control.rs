//! Makes every PhotoCraft launch Steppe-ready, without Start-PhotoCraft-Steppe.bat.
//!
//! The upscale script drives PhotoCraft through its localhost control server. PhotoCraft
//! reads the server settings from the command line, or else from environment variables
//! (PHOTOCRAFT_CONTROL_PORT, _CONTROL_TOKEN_FILE, _AUTOMATION_READ_ROOT/_WRITE_ROOT).
//! This DLL is loaded before PhotoCraft's main() parses them, so when a window was
//! started without them we set the variables in our own process.
//!
//! No fixed port: we ask for port 0, Windows picks a free one, and when a menu item is
//! clicked we look up which port this process is listening on. Each window also gets
//! its own token file, so any number of windows can upscale independently.

use std::ffi::c_void;
use std::path::PathBuf;

#[link(name = "iphlpapi")]
extern "system" {
    fn GetExtendedTcpTable(table: *mut c_void, size: *mut u32, sort: i32, af: u32, class: u32, reserved: u32) -> u32;
}

const VARS: [&str; 4] = [
    "PHOTOCRAFT_CONTROL_PORT",
    "PHOTOCRAFT_CONTROL_TOKEN_FILE",
    "PHOTOCRAFT_AUTOMATION_READ_ROOT",
    "PHOTOCRAFT_AUTOMATION_WRITE_ROOT",
];

/// Port given at launch (--control N, or the variable set by someone else).
static mut GIVEN_PORT: Option<u16> = None;
static mut TOKEN_FILE: Option<PathBuf> = None;


fn arg_value(name: &str) -> Option<String> {
    let mut args = std::env::args();
    let eq = format!("{name}=");
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
        if let Some(v) = a.strip_prefix(&eq) {
            return Some(v.to_string());
        }
    }
    None
}

fn work_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("PhotoCraftSteppe")
}

/// Called from DllMain, before PhotoCraft's main() reads its settings.
pub fn prepare() {
    let given = arg_value("--control").or_else(|| std::env::var("PHOTOCRAFT_CONTROL_PORT").ok());
    if let Some(p) = given {
        // Started by Steppe's launcher (or someone set it up): keep their settings.
        let token = arg_value("--control-token-file").or_else(|| std::env::var("PHOTOCRAFT_CONTROL_TOKEN_FILE").ok());
        unsafe {
            GIVEN_PORT = p.parse().ok().filter(|&p| p != 0);
            TOKEN_FILE = token.map(PathBuf::from);
        }
        crate::log(&format!("control: using the control settings given at launch (port {p})"));
        return;
    }
    let dir = work_dir();
    let _ = std::fs::create_dir_all(&dir);
    let token = dir.join(format!("control-{}.token", std::process::id()));
    std::env::set_var(VARS[0], "0"); // Windows picks a free port
    std::env::set_var(VARS[1], &token);
    std::env::set_var(VARS[2], &dir);
    std::env::set_var(VARS[3], &dir);
    unsafe { TOKEN_FILE = Some(token) };
    mark_created();
    crate::log("control: started without launcher; enabled the control server on a free port");
}

/// This window's control token file, if it has a control server.
pub fn token_file() -> Option<PathBuf> {
    unsafe { (*std::ptr::addr_of!(TOKEN_FILE)).clone() }
}

/// This window's control port: the one given at launch, or the loopback port this
/// process is listening on.
pub fn port() -> Option<u16> {
    if let Some(p) = unsafe { GIVEN_PORT } {
        return Some(p);
    }
    listening_port()
}

/// The 127.0.0.1 TCP port this process listens on (MIB_TCPTABLE_OWNER_PID).
fn listening_port() -> Option<u16> {
    const AF_INET: u32 = 2;
    const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
    let pid = std::process::id();
    let mut size = 0u32;
    unsafe {
        GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0);
        let mut buf = vec![0u32; size as usize / 4 + 64];
        size = (buf.len() * 4) as u32;
        if GetExtendedTcpTable(buf.as_mut_ptr() as *mut c_void, &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 {
            return None;
        }
        let n = buf[0] as usize;
        // rows: state, local addr, local port, remote addr, remote port, owning pid
        for row in buf[1..].chunks_exact(6).take(n) {
            let loopback = row[1] == u32::from_ne_bytes([127, 0, 0, 1]);
            if row[5] == pid && loopback {
                return Some(u16::from_be(row[2] as u16));
            }
        }
    }
    None
}

static mut CREATED_TOKEN: bool = false;

/// Marks the token file as ours (we picked its name), so we delete it at exit.
fn mark_created() {
    unsafe { CREATED_TOKEN = true };
}

/// At process exit: delete the per-window token file we created.
pub fn remove_own_token() {
    unsafe {
        if CREATED_TOKEN {
            if let Some(t) = (*std::ptr::addr_of!(TOKEN_FILE)).as_ref() {
                let _ = std::fs::remove_file(t);
            }
        }
    }
}
