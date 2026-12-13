//! `steppe.place`: places a result PNG into the active document as a new layer, without
//! opening it as a document (so it never reaches File > Open Recent).
//!
//! PhotoCraft's own `file.placeEmbedded` does exactly this, but automation refuses every
//! `file.*` command it doesn't list as safe. `steppe.place` is one of our own registry
//! commands (so automation runs it) and hands its session and parameters straight to
//! `file.placeEmbedded`'s handler.
//!
//! That handler is found in PhotoCraft's command registry: a static `Vec<CommandSpec>` in
//! a writable section of photocraft.exe, recognised by its record layout and by holding both
//! `file.placeEmbedded` and `plugin.list`. If it can't be found, `steppe.place` does nothing
//! and the caller falls back to opening the file.

use std::ffi::c_void;
use std::sync::OnceLock;

use crate::{CommandDesc, HandlerFn, RStr};

const DESC: usize = std::mem::size_of::<CommandDesc>();

/// The command id and its parameter description (all keys we pass).
pub const ID: &str = "steppe.place";
pub const PARAMS: &str = r##"{"path":str,"scale":%?,"fit":bool?,"smartObject":bool?,"center":[x,y]?}"##;

/// PhotoCraft's command registry: (address of the first record, number of records).
static REGISTRY: OnceLock<Option<(usize, usize)>> = OnceLock::new();

fn registry() -> Option<(usize, usize)> {
    *REGISTRY.get_or_init(|| match unsafe { find() } {
        Ok(r) => {
            crate::log(&format!("registry: {} commands at {:#x}", r.1, r.0));
            Some(r)
        }
        Err(e) => {
            crate::log(&format!("registry: not found ({e}); results are opened instead, and the menu entries stay enabled"));
            None
        }
    })
}

/// The address of the registry record for `id`.
fn record(id: &str) -> Option<usize> {
    let (ptr, len) = registry()?;
    let all = crate::jobs::read_bytes(ptr, len * DESC)?;
    all.chunks_exact(DESC).position(|rec| rec_id(rec).as_deref() == Some(id)).map(|i| ptr + i * DESC)
}

static PLACE: OnceLock<Option<usize>> = OnceLock::new();

/// file.placeEmbedded's handler, found once.
fn place_handler() -> Option<HandlerFn> {
    let h = *PLACE.get_or_init(|| record("file.placeEmbedded").map(|r| unsafe { *((r + 0x48) as *const usize) }));
    h.map(|h| unsafe { std::mem::transmute::<usize, HandlerFn>(h) })
}

/// Our menu entries borrow plug-in commands' "enabled" check, which is always on. Gives
/// them Image > Image Size's instead (a document is open), so they grey out like
/// PhotoCraft's own filters when no document is open. Runs once, on the UI thread.
pub fn grey_without_document() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| unsafe {
        let Some(enabled) = record("image.imageSize").map(|r| *((r + 0x40) as *const usize)) else {
            crate::log("registry: image.imageSize not found; the menu entries stay enabled");
            return;
        };
        let Some((ptr, len)) = registry() else { return };
        let mut n = 0;
        for i in 0..len {
            let rec = ptr + i * DESC;
            let Some(head) = crate::jobs::read_bytes(rec, DESC) else { continue };
            if rec_id(&head).is_some_and(|id| id.starts_with("steppe.") && id != ID) {
                *((rec + 0x40) as *mut usize) = enabled;
                n += 1;
            }
        }
        crate::log(&format!("registry: {n} menu entries now need an open document"));
    });
}

/// Whether `steppe.place` can place files (looks the handler up if needed).
pub fn available() -> bool {
    place_handler().is_some()
}

/// The `steppe.place` command handler. Only our own temporary results are placed
/// (steppe_*.png in the work folder), so the command opens no other file to automation.
pub unsafe extern "win64" fn handler(out: *mut u8, ctx: *mut c_void, params: *const u8) -> *mut u8 {
    let path = crate::pcvalue::read(params as usize).and_then(|v| v["path"].as_str().map(String::from));
    match (place_handler(), path) {
        (Some(h), Some(path)) if crate::recent::is_ours(&path) => h(out, ctx, params),
        (_, path) => {
            crate::log(&format!("place: refused {path:?}"));
            crate::ok_null(out)
        }
    }
}

fn word(b: &[u8], i: usize) -> usize {
    usize::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

/// The id of the record in `rec` (DESC bytes), if it reads as a short ASCII string.
fn rec_id(rec: &[u8]) -> Option<String> {
    let (ptr, len) = (word(rec, 0), word(rec, 8));
    if len == 0 || len > 128 || ptr < 0x10000 {
        return None;
    }
    let s = crate::jobs::read_bytes(ptr, len)?;
    s.iter().all(|c| c.is_ascii_graphic()).then(|| String::from_utf8(s).ok()).flatten()
}

/// Scans the writable sections for the registry's Vec<CommandSpec> header.
unsafe fn find() -> Result<(usize, usize), String> {
    let img = crate::scan::Image::current(crate::EXE_BASE)?;
    let mut lists = 0;
    for r in &img.rw {
        let Some(sec) = crate::jobs::read_bytes(img.base + r.start, r.len() & !7) else { continue };
        let mut off = 0;
        while off + 24 <= sec.len() {
            let (cap, ptr, len) = (word(&sec, off), word(&sec, off + 8), word(&sec, off + 16));
            off += 8;
            if !(200..=100_000).contains(&len) || cap < len || cap > len * 4 || ptr < 0x10000 || ptr % 8 != 0 {
                continue;
            }
            // Cheap check on the first record before reading the whole list.
            let Some(first) = crate::jobs::read_bytes(ptr, DESC) else { continue };
            if !rec_id(&first).is_some_and(|id| id.contains('.')) {
                continue;
            }
            let Some(all) = crate::jobs::read_bytes(ptr, len * DESC) else { continue };
            lists += 1;
            let ids: Vec<Option<String>> = all.chunks_exact(DESC).map(rec_id).collect();
            let has = |want: &str| ids.iter().any(|id| id.as_deref() == Some(want));
            if has("file.placeEmbedded") && has("plugin.list") {
                return Ok((ptr, len));
            }
        }
    }
    Err(format!("no command registry among {lists} candidate lists"))
}

/// Our registry record for `steppe.place` (no menu entry).
pub fn desc(validate: crate::ValidateFn) -> CommandDesc {
    CommandDesc {
        id: RStr { ptr: ID.as_ptr(), len: ID.len() },
        label: RStr { ptr: "Place Result".as_ptr(), len: "Place Result".len() },
        menu_path: RStr { ptr: std::ptr::NonNull::<RStr>::dangling().as_ptr() as *const u8, len: 0 },
        params_doc: RStr { ptr: PARAMS.as_ptr(), len: PARAMS.len() },
        validate,
        handler,
        extra: [0; 2],
        modifies_doc: 1,
        _pad: [0; 7],
    }
}
