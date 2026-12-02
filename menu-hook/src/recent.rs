//! Keeps the plug-in's temporary files out of File > Open Recent.
//!
//! To add a filter's result as a layer, the result PNG is opened as a temporary tab
//! (automation can't place files), and PhotoCraft records every opened file in its
//! recent list. Nothing in PhotoCraft's automation removes one entry, so after a run
//! we remove our own entries ourselves:
//!  * in memory, on the UI thread (frame hook): find the recent-files list in the App
//!    (a short Vec of path strings that contains the file we just opened) and drop the
//!    entries that are ours;
//!  * on disk, in %APPDATA%\PhotoCraft\preferences.json (fileHandling.recentFiles),
//!    so they don't come back at the next start.
//! "Ours" means: inside %LOCALAPPDATA%\PhotoCraftSteppe and named steppe_*.png. Nothing
//! else is ever removed; if the list can't be found, nothing is changed.

use std::ffi::c_void;
use std::sync::Mutex;

#[link(name = "kernel32")]
extern "system" {
    fn GetProcessHeap() -> *mut c_void;
    fn HeapFree(h: *mut c_void, f: u32, p: *mut c_void) -> i32;
}

/// Set by the upscale thread after it closed the temporary tab; handled on the next frame.
static PENDING: Mutex<Option<String>> = Mutex::new(None);
/// Where the lists were found last time (offset in App, element size), to skip the search.
static mut FOUND: Vec<(usize, usize)> = Vec::new();

/// Asks the frame hook to clean the recent list; `opened` is the file we just opened.
pub fn request_cleanup(opened: &std::path::Path) {
    *PENDING.lock().unwrap() = Some(opened.display().to_string());
    crate::progress::request_repaint();
}

fn norm(s: &str) -> String {
    s.replace('/', "\\").to_lowercase()
}

/// One of the plug-in's temporary files?
fn is_ours(path: &str) -> bool {
    let dir = norm(&crate::upscale::work_dir().display().to_string());
    let p = norm(path);
    let Some(name) = p.strip_prefix(&dir).and_then(|r| r.strip_prefix('\\')) else { return false };
    name.starts_with("steppe_") && name.ends_with(".png") && !name.contains('\\')
}

/// Called by the frame hook on PhotoCraft's UI thread.
pub unsafe fn on_frame(app: *mut u8) {
    let Some(opened) = PENDING.lock().unwrap().take() else { return };
    let saved = saved_recent_files();
    let removed = clean_memory(app, &opened, &saved);
    match removed {
        Ok(n) => crate::log(&format!("recent files: removed {n} temporary entr{} from the in-memory list", if n == 1 { "y" } else { "ies" })),
        Err(e) => crate::log(&format!("recent files: in-memory list left unchanged ({e})")),
    }
    // The saved copy, so the entries don't return at the next start. Done after the
    // in-memory list is clean, so a later save by PhotoCraft agrees with it.
    match clean_preferences_file() {
        Ok(0) => {}
        Ok(n) => crate::log(&format!("recent files: removed {n} temporary entr{} from preferences.json", if n == 1 { "y" } else { "ies" })),
        Err(e) => crate::log(&format!("recent files: preferences.json left unchanged ({e})")),
    }
}

/// Bytes of the string an element starts with: String / OsString-on-Windows both
/// begin with Vec<u8> { cap, ptr, len }.
fn elem_str(e: usize) -> Option<Vec<u8>> {
    crate::jobs::string_at(e)
}

/// The recent list as last saved by PhotoCraft (normalized paths).
fn saved_recent_files() -> Vec<String> {
    let Some(file) = preferences_file() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    v.pointer("/fileHandling/recentFiles")
        .and_then(|l| l.as_array())
        .map(|a| a.iter().filter_map(|e| e.as_str().map(norm)).collect())
        .unwrap_or_default()
}

/// The entries of a plausible Vec<path string> at `field` with element size `stride`
/// that holds `opened`.
unsafe fn list_at(field: usize, stride: usize, opened: &str) -> Option<Vec<String>> {
    // Every read here is a safe copy: `field` is a guess, and so is any pointer in it.
    let (cap, ptr, len) = crate::jobs::read_header(field)?;
    if len == 0 || len > 100 || cap < len || cap > 1000 || ptr < 0x10000 {
        return None;
    }
    let want = norm(opened);
    let mut entries = Vec::with_capacity(len);
    for i in 0..len {
        let s = elem_str(ptr + i * stride)?;
        let s = std::str::from_utf8(&s).ok()?;
        // every element must look like a file path
        if !(s.len() > 3 && (s.as_bytes()[1] == b':' || s.starts_with("\\\\"))) {
            return None;
        }
        entries.push(norm(s));
    }
    entries.contains(&want).then_some(entries)
}

/// Finds the recent list (Vec of String or PathBuf, 24 or 32 bytes each) in the App
/// struct and removes our entries. PhotoCraft keeps more than one copy of its
/// preferences (the live one and the last-saved one it compares against), so every
/// list that still holds the file is cleaned, provided it looks like a recent list:
/// at least half of its other entries are in the saved recent list. The temporary tab
/// is already closed at this point, so the open-documents list no longer holds it.
unsafe fn clean_memory(app: *mut u8, opened: &str, saved: &[String]) -> Result<usize, String> {
    const SEARCH: usize = 0x10000; // App is ~0x6000 bytes in the build this was written for
    const STRIDES: [usize; 2] = [24, 32];
    const MAX_LISTS: usize = 4;
    let base = app as usize;
    let known = (*std::ptr::addr_of!(FOUND)).clone();
    let mut lists: Vec<(usize, usize)> = known.iter().copied().filter(|&(off, s)| list_at(base + off, s, opened).is_some()).collect();
    if lists.is_empty() {
        for off in (0..SEARCH).step_by(8) {
            for &stride in &STRIDES {
                if let Some(entries) = list_at(base + off, stride, opened) {
                    let others: Vec<&String> = entries.iter().filter(|e| !is_ours(e)).collect();
                    let matched = others.iter().filter(|e| saved.contains(e)).count();
                    let recent_like = others.is_empty() || matched * 2 >= others.len();
                    crate::log(&format!(
                        "recent files: candidate app+{off:#x} ({stride}-byte entries, {} entries, {matched} saved){}",
                        entries.len(),
                        if recent_like { "" } else { " - not a recent list" }
                    ));
                    if recent_like {
                        lists.push((off, stride));
                    }
                }
            }
        }
        if lists.is_empty() {
            return Err(format!("no recent list holding {opened} found"));
        }
        if lists.len() > MAX_LISTS {
            return Err(format!("{} lists hold {opened}; not guessing", lists.len()));
        }
        FOUND = lists.clone();
    }
    let mut removed = 0;
    for (off, stride) in lists {
        removed += remove_ours((base + off) as *mut usize, stride);
    }
    Ok(removed)
}

/// Removes our entries from the Vec at `v` (elements `stride` bytes, starting with a
/// heap-allocated string buffer).
unsafe fn remove_ours(v: *mut usize, stride: usize) -> usize {
    let Some((_, ptr, mut len)) = crate::jobs::read_header(v as usize) else { return 0 };
    let mut removed = 0;
    let mut i = 0;
    while i < len {
        let e = ptr + i * stride;
        let ours = elem_str(e).map_or(false, |b| std::str::from_utf8(&b).map_or(false, is_ours));
        if ours {
            let Some((cap, buf, _)) = crate::jobs::read_header(e) else { break };
            if cap != 0 {
                HeapFree(GetProcessHeap(), 0, buf as *mut c_void);
            }
            std::ptr::copy((e + stride) as *const u8, e as *mut u8, (len - i - 1) * stride);
            len -= 1;
            removed += 1;
        } else {
            i += 1;
        }
    }
    *v.add(2) = len;
    removed
}

/// Removes our entries from fileHandling.recentFiles in preferences.json.
fn preferences_file() -> Option<std::path::PathBuf> {
    std::env::var_os("PHOTOCRAFT_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("PhotoCraft")))
        .map(|d| d.join("preferences.json"))
}

fn clean_preferences_file() -> Result<usize, String> {
    let file = preferences_file().ok_or("no settings folder")?;
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("preferences.json: {e}"))?;
    let Some(list) = v.pointer_mut("/fileHandling/recentFiles").and_then(|l| l.as_array_mut()) else { return Ok(0) };
    let before = list.len();
    list.retain(|e| !e.as_str().map_or(false, is_ours));
    let removed = before - list.len();
    if removed == 0 {
        return Ok(0);
    }
    let pretty = text.trim_start().starts_with("{\n") || text.contains("\n  \"");
    let out = if pretty { serde_json::to_string_pretty(&v) } else { serde_json::to_string(&v) }.map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.steppe-tmp");
    std::fs::write(&tmp, out).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(removed)
}
