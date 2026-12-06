//! Option dialogs in PhotoCraft's own UI.
//!
//! PhotoCraft draws a parameter dialog (choices, checkboxes, numbers, sliders, Preview)
//! for its .wasm plug-ins from the plug-in's manifest. So for every Filter > Steppe entry
//! we install, in memory and once per session, a tiny plug-in (wasm-stub) whose manifest
//! declares that entry's options:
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
static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// Starts the background install of one plug-in per filter, once PhotoCraft's control
/// server answers.
pub fn install_all_later() {
    if filters::all().is_empty() {
        return;
    }
    std::thread::spawn(|| {
        let mut pc = None;
        for _ in 0..120 {
            if let Ok(c) = crate::upscale::Control::connect() {
                pc = Some(c);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let Some(mut pc) = pc else {
            log("dialogs: control server never answered; option dialogs unavailable");
            return;
        };
        let mut ok = 0;
        for f in filters::all() {
            let r = module_for(&f.manifest()).and_then(|m| {
                let data = base64(&m);
                // PhotoCraft refuses commands while one of its modal dialogs (e.g. a
                // startup prompt) is open: wait for it to close (up to 10 minutes).
                let mut tries = 0;
                loop {
                    match pc.exec("plugin.install", json!({ "data": data, "replace": true })) {
                        Err(e) if e.contains("modal dialog") && tries < 600 => {
                            tries += 1;
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                        r => break r,
                    }
                }
            });
            match r {
                Ok(_) => ok += 1,
                Err(e) => log(&format!("dialogs: could not register {} ({e})", f.id)),
            }
        }
        log(&format!("dialogs: {ok} of {} option dialogs registered", filters::all().len()));
        INSTALLED.store(true, std::sync::atomic::Ordering::SeqCst);
    });
}

/// Menu click on a Steppe entry: open its option dialog (from a thread: the control
/// server is answered by the UI thread we are on).
pub fn open_dialog(index: usize) {
    note_ui_thread(); // menu commands run on the UI thread
    let Some(f) = filters::all().get(index) else { return };
    let id = f.id.clone();
    if crate::progress::running() {
        crate::show_message("An upscale is already running in this window. Wait for it to finish.", 0x40);
        return;
    }
    std::thread::spawn(move || {
        let mut pc = match crate::upscale::Control::connect()
            .and_then(|mut pc| pc.call("ui.menu.invoke", json!({ "id": format!("plugin.filter.{id}") })).map(|_| pc))
        {
            Ok(pc) => pc,
            Err(e) => {
                log(&format!("dialogs: could not open the dialog for {id} ({e}); running with defaults"));
                if let Some(i) = filters::all().iter().position(|f| f.id == id) {
                    crate::upscale::start(i, json!({}));
                }
                return;
            }
        };
        // The dialog is open: from here on, problems only cost a nicety, never the run.
        let dialogs = match pc.call("ui.inspect", json!({})) {
            Ok(d) => d,
            Err(e) => return log(&format!("dialogs: could not inspect the dialog for {id} ({e})")),
        };
        for d in dialogs["dialogs"].as_array().into_iter().flatten() {
            if d["fields"]["id"].as_str() != Some(id.as_str()) {
                continue;
            }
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
            if let Some(spec) = d["fields"]["__spec"].as_str() {
                if let Some(fixed) = filters::all().iter().find(|f| f.id == id).and_then(|f| f.dialog_spec(spec)) {
                    set("__spec", json!(fixed));
                }
            }
            // Last options chosen for this entry (skipping ones it no longer has).
            for (field, value) in saved_options(&id) {
                if field != "id" && d["fields"].get(&field).is_some() {
                    set(&field, value);
                }
            }
        }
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

#[allow(dead_code)]
pub fn installed() -> bool {
    INSTALLED.load(std::sync::atomic::Ordering::SeqCst)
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
