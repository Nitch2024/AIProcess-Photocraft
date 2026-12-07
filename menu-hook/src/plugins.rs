//! Option dialogs in PhotoCraft's own UI.
//!
//! PhotoCraft draws a parameter dialog (choices, checkboxes, numbers, sliders, Preview)
//! for its .wasm plug-ins from the plug-in's manifest. So when a menu entry is clicked
//! we install, in memory, a tiny plug-in (wasm-stub) whose manifest declares that
//! entry's options, and remove it again once its dialog is open:
//!  * the Steppe menu entry opens that plug-in's dialog (ui.menu.invoke of
//!    "plugin.filter.<id>");
//!  * when the dialog's OK runs `plugin.run` for one of our ids, our hook takes the
//!    chosen options and starts the upscale (upscale.rs) instead of running the wasm.
//!    The stub's own filter leaves pixels untouched, so Preview shows the image as is.

use crate::{log, filters};
use serde_json::json;

/// The stub module, built from ../wasm-stub (cargo build --release --target wasm32-unknown-unknown).
static STUB: &[u8] = include_bytes!("../../wasm-stub/target/wasm32-unknown-unknown/release/steppe_stub.wasm");
const MARKER: &[u8] = b"STEPPE-PHOTOCRAFT-MANIFEST-SLOT-V1";
const SLOT: usize = 16384;

type HandlerFn = unsafe extern "win64" fn(*mut u8, *mut std::ffi::c_void, *const u8) -> *mut u8;
static mut PLUGIN_RUN_ORIG: Option<HandlerFn> = None;

/// The stub with `manifest` written into its manifest slot (padded with spaces).
fn module_for(manifest: &str) -> Result<Vec<u8>, String> {
    let at = STUB.windows(MARKER.len()).position(|w| w == MARKER).ok_or("plug-in template has no manifest slot")?;
    if manifest.len() > SLOT {
        return Err(format!("manifest is {} bytes (limit {SLOT})", manifest.len()));
    }
    let mut m = STUB.to_vec();
    m[at..at + SLOT].fill(b' ');
    m[at..at + manifest.len()].copy_from_slice(manifest.as_bytes());
    Ok(m)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// Registers the entry's stub plug-in just long enough to open its dialog: an installed
/// plug-in also gets a Filter > Plug-ins menu item, which we don't want. The open dialog
/// keeps its own copy of the options, and its OK is caught by `plugin_run_hook` by id.
fn install_stub(pc: &mut crate::upscale::Control, f: &filters::Filter, lists: &filters::Lists) -> Result<(), String> {
    let data = base64(&module_for(&f.manifest(lists))?);
    pc.exec("plugin.install", json!({ "data": data, "replace": true })).map(|_| ())
}

/// Unregisters the stub. PhotoCraft refuses this while any modal dialog is open,
/// including ours, so it waits for the dialog to close (OK or Cancel).
fn remove_stub(pc: &mut crate::upscale::Control, id: &str) {
    for _ in 0..36000 {
        match pc.exec("plugin.remove", json!({ "id": id })) {
            Err(e) if e.contains("modal dialog") => std::thread::sleep(std::time::Duration::from_millis(250)),
            Err(e) => return log(&format!("dialogs: could not unregister {id} ({e})")),
            Ok(_) => return,
        }
    }
}

/// Our open dialog for entry `id`, if any.
fn find_dialog(pc: &mut crate::upscale::Control, id: &str) -> Option<serde_json::Value> {
    let all = pc.call("ui.inspect", json!({})).ok()?;
    all["dialogs"].as_array()?.iter().find(|d| d["fields"]["id"].as_str() == Some(id)).cloned()
}

/// Menu click on an entry: open its option dialog (from a thread: the control server is
/// answered by the UI thread we are on). PhotoCraft can't change a dialog's choices
/// while it is open, so when a choice changes what the others can offer (e.g. a scale
/// some models don't have), the dialog is reopened with the new lists, keeping the
/// values set so far.
pub fn open_dialog(index: usize) {
    note_ui_thread(); // menu commands run on the UI thread
    let Some(f) = filters::all().get(index) else { return };
    let id = f.id.clone();
    if crate::progress::running() {
        crate::show_message("An upscale is already running in this window. Wait for it to finish.", 0x40);
        return;
    }
    std::thread::spawn(move || {
        let f = &filters::all()[index];
        let defaults = |e: String| {
            log(&format!("dialogs: could not open the dialog for {id} ({e}); running with defaults"));
            crate::upscale::start(index, json!({}));
        };
        let mut pc = match crate::upscale::Control::connect() {
            Ok(pc) => pc,
            Err(e) => return defaults(e),
        };
        // Last options chosen for this entry (ones it no longer has are ignored).
        let mut state = saved_options(&id);
        let mut first = true;
        loop {
            let (lists, st) = f.allowed(&state);
            let opened = install_stub(&mut pc, f, &lists)
                .and_then(|_| pc.call("ui.menu.invoke", json!({ "id": format!("plugin.filter.{id}") })).map(|_| ()));
            if let Err(e) = opened {
                remove_stub(&mut pc, &id);
                return if first { defaults(e) } else { log(&format!("dialogs: could not reopen the dialog for {id} ({e})")) };
            }
            first = false;
            // The dialog is open: from here on, problems only cost a nicety, never the run.
            let Some(d) = find_dialog(&mut pc, &id) else { break };
            let mut set = |field: &str, value: serde_json::Value| {
                if let Err(e) = pc.call("ui.dialog.set", json!({ "dialog": d["id"], "field": field, "value": value })) {
                    log(&format!("dialogs: could not set {id}.{field} ({e})"));
                }
            };
            // PhotoCraft 0.23 gives plug-in dialogs a Preview checkbox (our stub has
            // nothing to preview); clearing these fields removes it. 0.24 has neither.
            for field in ["__preview", "__filter"] {
                if d["fields"].get(field).is_some() {
                    set(field, json!(null));
                }
            }
            // 0.23 lists a choice's default first; put the entry's own order back.
            if let Some(fixed) = d["fields"]["__spec"].as_str().and_then(|spec| f.dialog_spec(spec, &lists)) {
                set("__spec", json!(fixed));
            }
            for (field, value) in &st {
                if d["fields"].get(field).map_or(false, |v| v != value) {
                    set(field, value.clone());
                }
            }
            // Watch the dialog until it closes (OK or Cancel), reopening it when a
            // change of choice changes the lists.
            let mut reopen = None;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let Some(d) = find_dialog(&mut pc, &id) else { break };
                let mut now = st.clone();
                for o in &f.options {
                    if let Some(v) = d["fields"].get(&o.name).filter(|v| !v.is_null()) {
                        now.insert(o.name.clone(), v.clone());
                    }
                }
                if f.allowed(&now).0 != lists {
                    let _ = pc.call("ui.dialog.cancel", json!({ "dialog": d["id"] }));
                    reopen = Some(now);
                    break;
                }
            }
            match reopen {
                Some(now) => state = now,
                None => break,
            }
        }
        remove_stub(&mut pc, &id);
    });
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

/// PhotoCraft's UI thread (recorded by the per-frame hook). The dialog's OK runs
/// plugin.run there; Preview runs it on worker threads.
static UI_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn note_ui_thread() {
    UI_THREAD.store(unsafe { GetCurrentThreadId() }, std::sync::atomic::Ordering::Relaxed);
}

/// Replaces `plugin.run`'s handler (called from the registry hook).
pub unsafe fn hook_plugin_run(handler: &mut HandlerFn) {
    PLUGIN_RUN_ORIG = Some(*handler);
    *handler = plugin_run_hook;
}

/// plugin.run {"id": ..., "params": {...}} (or the parameters at the top level).
unsafe extern "win64" fn plugin_run_hook(out: *mut u8, ctx: *mut std::ffi::c_void, params: *const u8) -> *mut u8 {
    let v = crate::pcvalue::read(params as usize);
    let id = v.as_ref().and_then(|v| v["id"].as_str().map(String::from));
    // OK runs on the UI thread; Preview runs on worker threads and gets the stub's
    // untouched pixels (the original handler).
    let on_ui = GetCurrentThreadId() == UI_THREAD.load(std::sync::atomic::Ordering::Relaxed);
    if let Some(index) = id.as_deref().and_then(|id| filters::all().iter().position(|f| f.id == id)).filter(|_| on_ui) {
        let v = v.unwrap();
        let chosen = match v.get("params") {
            Some(p) if p.is_object() => p.clone(),
            _ => v.clone(),
        };
        log(&format!("dialogs: {} OK with {chosen}", filters::all()[index].id));
        save_options(&filters::all()[index].id, &chosen);
        crate::upscale::start(index, chosen);
        // Ok(null): nothing for PhotoCraft to do; the upscale edits the document itself.
        *(out as *mut i64) = -1;
        *out.add(8) = 0;
        return out;
    }
    match PLUGIN_RUN_ORIG {
        Some(orig) => orig(out, ctx, params),
        None => out,
    }
}

/// Options chosen per entry, kept across sessions: %LOCALAPPDATA%\PhotoCraftSteppe\options.json
fn options_file() -> std::path::PathBuf {
    crate::upscale::work_dir().join("options.json")
}

fn load_options() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read(options_file()).ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn saved_options(id: &str) -> serde_json::Map<String, serde_json::Value> {
    load_options().get(id).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

fn save_options(id: &str, chosen: &serde_json::Value) {
    let Some(obj) = chosen.as_object() else { return };
    let mut all = load_options();
    let mut o = obj.clone();
    o.remove("id");
    all.insert(id.to_string(), serde_json::Value::Object(o));
    let _ = std::fs::create_dir_all(crate::upscale::work_dir());
    if let Err(e) = std::fs::write(options_file(), serde_json::to_vec_pretty(&all).unwrap_or_default()) {
        log(&format!("dialogs: could not save options ({e})"));
    }
}
