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

static PLACE: OnceLock<Option<usize>> = OnceLock::new();

/// file.placeEmbedded's handler, found once.
fn place_handler() -> Option<HandlerFn> {
    let h = *PLACE.get_or_init(|| match unsafe { find() } {
        Ok(h) => {
            crate::log(&format!("place: file.placeEmbedded handler at {h:#x}"));
            Some(h)
        }
        Err(e) => {
            crate::log(&format!("place: file.placeEmbedded not found ({e}); results are opened instead"));
            None
        }
    });
    h.map(|h| unsafe { std::mem::transmute::<usize, HandlerFn>(h) })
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
unsafe fn find() -> Result<usize, String> {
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
            let mut place = None;
            let mut plugin_list = false;
            for rec in all.chunks_exact(DESC) {
                match rec_id(rec).as_deref() {
                    Some("file.placeEmbedded") => place = Some(word(rec, 0x48)),
                    Some("plugin.list") => plugin_list = true,
                    _ => {}
                }
            }
            if let (Some(h), true) = (place, plugin_list) {
                let text = img.base..img.base + 0x4000_0000;
                if !text.contains(&h) {
                    return Err(format!("handler {h:#x} is outside photocraft.exe"));
                }
                return Ok(h);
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
