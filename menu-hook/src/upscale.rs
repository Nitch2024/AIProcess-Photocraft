//! Runs a Filter > Steppe entry (filters.rs) inside PhotoCraft, without Python.
//!
//! On a background thread, so PhotoCraft's UI never waits:
//!  1. connect to this window's own control server (localhost JSON lines, HMAC handshake);
//!  2. export the flattened document to PNG (`app.save` into the automation folder);
//!  3. run the filter's command, turning sd-cli progress bars into status bar progress;
//!  4. resize the document to the result's size and add the result as a new top layer
//!     (placed with our `steppe.place` command, place.rs, so nothing is opened; if that
//!     isn't available, opened as a temporary tab, copied in and closed, and the tab's
//!     entry removed from Open Recent, recent.rs).
//! Every temporary file is deleted at the end, whatever the outcome.

use crate::filters::Filter;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;

/// Starts filter `index` with the options chosen in its dialog (missing ones take their
/// defaults), unless a run is already going in this window.
pub fn start(index: usize, chosen: Value) {
    let Some(filter) = crate::filters::all().get(index).cloned() else { return };
    if crate::progress::running() {
        crate::show_message("An upscale is already running in this window. Wait for it to finish.", 0x40);
        return;
    }
    let values = match filter.values(&chosen) {
        Ok(v) => v,
        Err(e) => return crate::show_message(&format!("{}: {e}", filter.label), 0x30),
    };
    let missing = filter.missing_files(&values);
    if !missing.is_empty() {
        let list = missing.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("
");
        crate::log(&format!("{}: missing for {}: {list}", filter.id, filter.describe(&values)));
        // An unfilled {placeholder} means the model has no file at all for this choice
        // (e.g. a scale it wasn't trained for), not a file to download.
        if list.contains('{') {
            return crate::show_message(
                &format!("{} has no model for {}.

Pick another scale or model.", filter.label, filter.describe(&values)),
                0x30,
            );
        }
        return crate::show_message(
            &format!("{} can't run with {}: this combination isn't available.

Missing:
{list}", filter.label, filter.describe(&values)),
            0x30,
        );
    }
    crate::progress::handle_line(&format!("begin {}", filter.label));
    std::thread::spawn(move || {
        crate::progress::init_worker_thread();
        match run(&filter, &values) {
            Ok(()) => crate::progress::handle_line("end done"),
            Err(e) => {
                crate::log(&format!("{} failed: {e}", filter.id));
                crate::progress::handle_line(&format!("error {}", e.replace('\n', "\\n")));
            }
        }
    });
}

fn progress(fraction: f64, text: &str) {
    let p = (fraction.clamp(0.0, 1.0) * 1000.0) as u32;
    crate::progress::handle_line(&format!("progress {p} {text}"));
}

pub fn work_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("PhotoCraftSteppe")
}

/// Deletes the files it holds when dropped (end of run, error or panic).
struct TempFiles(Vec<PathBuf>);
impl Drop for TempFiles {
    fn drop(&mut self) {
        for f in &self.0 {
            if f.exists() {
                if let Err(e) = std::fs::remove_file(f) {
                    crate::log(&format!("could not delete temporary file {} ({e})", f.display()));
                }
            }
        }
    }
}

// ---------------------------------------------------------------- control server client

pub(crate) struct Control {
    w: TcpStream,
    r: BufReader<TcpStream>,
    id: u64,
}

fn hmac_hex(key: &[u8], msg: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(key).expect("any key length");
    m.update(msg.as_bytes());
    m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(n: usize) -> String {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    let mut b = vec![0u8; n];
    unsafe { BCryptGenRandom(std::ptr::null_mut(), b.as_mut_ptr(), n as u32, 2 /* SYSTEM_PREFERRED_RNG */) };
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Control {
    /// Connects to this window's control server and authenticates: both sides prove they
    /// know the token with HMAC-SHA256(token, "photocraft-control-v1 <server|client>\n<clientNonce>\n<serverNonce>").
    /// PhotoCraft drops idle connections after about a minute, so connect right before use.
    pub(crate) fn connect() -> Res<Control> {
        let (port, token_file) = match (crate::control::port(), crate::control::token_file()) {
            (Some(p), Some(t)) => (p, t),
            _ => return Err("this PhotoCraft window's control server isn't running; close PhotoCraft and open it again".into()),
        };
        let token = std::fs::read_to_string(&token_file)
            .map_err(|e| format!("can't read the control token {} ({e})", token_file.display()))?;
        let token = token.trim().to_string();
        let s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("can't reach PhotoCraft's control server on port {port} ({e})"))?;
        s.set_read_timeout(Some(Duration::from_secs(300))).ok();
        let mut c = Control { r: BufReader::new(s.try_clone().map_err(|e| e.to_string())?), w: s, id: 0 };
        let client_nonce = random_hex(32);
        let ch = c.call("auth.challenge", json!({ "clientNonce": client_nonce }))?;
        let server_nonce = ch["serverNonce"].as_str().ok_or("control server sent no nonce")?.to_string();
        let expect = hmac_hex(token.as_bytes(), &format!("photocraft-control-v1 server\n{client_nonce}\n{server_nonce}"));
        if ch["serverProof"].as_str() != Some(expect.as_str()) {
            return Err("the control server's identity check failed (wrong token?)".into());
        }
        let proof = hmac_hex(token.as_bytes(), &format!("photocraft-control-v1 client\n{client_nonce}\n{server_nonce}"));
        c.call("auth", json!({ "proof": proof }))?;
        Ok(c)
    }

    pub(crate) fn call(&mut self, method: &str, params: Value) -> Res<Value> {
        self.id += 1;
        let line = json!({ "id": self.id, "method": method, "params": params }).to_string() + "\n";
        self.w.write_all(line.as_bytes()).map_err(|e| format!("{method}: {e}"))?;
        loop {
            let mut buf = String::new();
            if self.r.read_line(&mut buf).map_err(|e| format!("{method}: {e}"))? == 0 {
                return Err(format!("{method}: PhotoCraft closed the connection"));
            }
            if buf.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(buf.trim()).map_err(|e| format!("{method}: bad reply ({e})"))?;
            if v["id"].as_u64() != Some(self.id) {
                continue; // not ours (notifications)
            }
            if v["ok"].as_bool() == Some(true) {
                return Ok(v["result"].clone());
            }
            let err = v.get("error").map(|e| e.as_str().map(String::from).unwrap_or(e.to_string())).unwrap_or_default();
            return Err(format!("{method}: {err}"));
        }
    }

    pub(crate) fn exec(&mut self, command: &str, params: Value) -> Res<Value> {
        self.call("engine.execute", json!({ "command": command, "params": params }))
    }

    /// Every open tab, in order (inspect by index until "no document at index").
    fn documents(&mut self) -> Res<Vec<Value>> {
        let mut out = Vec::new();
        loop {
            match self.exec("document.inspect", json!({ "document": out.len() })) {
                Ok(d) => out.push(d),
                Err(e) if e.contains("no document at index") => return Ok(out),
                Err(e) => return Err(e),
            }
        }
    }
}

// ---------------------------------------------------------------- the run

fn local_stamp() -> String {
    #[repr(C)]
    struct SystemTime([u16; 8]);
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(t: *mut SystemTime);
    }
    let mut t = SystemTime([0; 8]);
    unsafe { GetLocalTime(&mut t) };
    format!("{:02}{:02}{:02}{:03}", t.0[4], t.0[5], t.0[6], t.0[7])
}

fn run(filter: &Filter, values: &serde_json::Map<String, Value>) -> Res<()> {
    progress(0.01, "Reading the document");
    let mut pc = Control::connect()?;
    let doc = pc.exec("document.inspect", json!({})).map_err(|e| format!("no document is open ({e})"))?;
    let name = doc["name"].as_str().unwrap_or("image");
    let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or("image".into());

    let dir = work_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {} ({e})", dir.display()))?;
    let stamp = format!("{}_{}", local_stamp(), std::process::id());
    let src = dir.join(format!("steppe_{stamp}_in.png"));
    let dst = dir.join(format!("steppe_{stamp}_out.png"));
    let _temp = TempFiles(vec![src.clone(), dst.clone()]);

    progress(0.03, &format!("Exporting '{stem}'"));
    export_flat(&mut pc, &src)?;
    if !src.exists() {
        return Err(format!("PhotoCraft did not write {}", src.display()));
    }
    drop(pc); // the command may run for minutes; PhotoCraft closes idle connections

    progress(0.08, &format!("Starting {}", filter.command.file_name().unwrap_or_default().to_string_lossy()));
    run_command(filter, &src, &dst, values)?;

    progress(0.98, "Adding the result to the document");
    let mut pc = Control::connect()?;
    // Layer name: the entry and its chosen choices, e.g. "Real-CUGAN x2 (Pro, Conservative)"
    let picks: Vec<String> = filter
        .options
        .iter()
        .filter(|o| o.in_layer_name && matches!(o.kind, crate::filters::OptKind::Choice(_)))
        .filter_map(|o| values.get(&o.name).and_then(|v| v.as_str()).map(String::from))
        .collect();
    let layer = if picks.is_empty() { filter.layer_name.clone() } else { format!("{} ({})", filter.layer_name, picks.join(", ")) };
    apply_result(&mut pc, &doc, &dst, &layer)
}

/// Adds `result` to the document as a new layer, first resizing the document (all its
/// layers) to the result's size.
/// Saves the active document as a PNG. With more than one layer, a merged duplicate is
/// saved and closed instead, so PhotoCraft doesn't warn that the layers were flattened.
fn export_flat(pc: &mut Control, path: &Path) -> Res<()> {
    let layers = pc.exec("layer.list", json!({}))?["layers"].as_array().map_or(0, |l| l.len());
    if layers <= 1 {
        return pc.call("app.save", json!({ "path": path })).map(|_| ());
    }
    let before = pc.documents()?;
    let active = pc.exec("document.inspect", json!({}))?;
    let key = |d: &Value| (d["path"].clone(), d["name"].clone());
    let src_idx = before.iter().position(|d| key(d) == key(&active));
    pc.exec("image.duplicate", json!({ "mergedOnly": true }))?;
    let dup_idx = before.len();
    if pc.documents()?.len() != dup_idx + 1 {
        return Err("PhotoCraft did not duplicate the document".into());
    }
    pc.exec("document.activate", json!({ "document": dup_idx }))?;
    let saved = pc.call("app.save", json!({ "path": path }));
    let closed = pc.exec("file.close", json!({ "document": dup_idx, "save": "discard" }));
    if let Some(i) = src_idx {
        let _ = pc.exec("document.activate", json!({ "document": i }));
    }
    saved?;
    closed.map(|_| ())
}

/// Width and height of a PNG, from its IHDR chunk.
fn png_size(path: &Path) -> Res<(u64, u64)> {
    let mut head = [0u8; 24];
    use std::io::Read;
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| format!("can't read {} ({e})", path.display()))?;
    if &head[12..16] != b"IHDR" {
        return Err(format!("{} is not a PNG", path.display()));
    }
    let n = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().unwrap()) as u64;
    Ok((n(16), n(20)))
}

/// Adds `result` to the document as a new layer: `apply_place` when our place command is
/// available (nothing is opened, so nothing reaches Open Recent), else `apply_in_place`.
fn apply_result(pc: &mut Control, doc: &Value, result: &Path, layer_name: &str) -> Res<()> {
    if crate::place::available() {
        apply_place(pc, doc, result, layer_name)
    } else {
        apply_in_place(pc, doc, result, layer_name)
    }
}

/// Places `result` in the document with `steppe.place` (place.rs), first resizing the
/// document to the result's size.
fn apply_place(pc: &mut Control, doc: &Value, result: &Path, layer_name: &str) -> Res<()> {
    let docs = pc.documents()?;
    let key = |d: &Value| (d["path"].clone(), d["name"].clone());
    let matches: Vec<usize> = docs.iter().enumerate().filter(|(_, d)| key(d) == key(doc)).map(|(i, _)| i).collect();
    if matches.len() != 1 {
        return Err(format!("can't tell which tab '{}' is ({} tabs match)", doc["name"].as_str().unwrap_or("?"), matches.len()));
    }
    let src = &docs[matches[0]];
    pc.exec("document.activate", json!({ "document": matches[0] }))?;
    let (w, h) = png_size(result)?;
    if (src["width"].as_u64(), src["height"].as_u64()) != (Some(w), Some(h)) {
        pc.exec("image.imageSize", json!({ "width": w, "height": h }))?;
    }
    let count = |pc: &mut Control| -> Res<usize> { Ok(pc.exec("layer.list", json!({}))?["layers"].as_array().map_or(0, |l| l.len())) };
    let layers = count(pc)?;
    let placed = pc.exec("steppe.place", json!({ "path": result, "fit": false, "scale": 100, "smartObject": false }))?;
    crate::log(&format!("place: {placed}"));
    // The place may run as a background job: wait for its layer.
    let start = Instant::now();
    while count(pc)? <= layers {
        if start.elapsed() > Duration::from_secs(120) {
            return Err("the result was not placed".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    pc.exec("layer.renameLayer", json!({ "name": layer_name }))?;
    Ok(())
}

fn apply_in_place(pc: &mut Control, doc: &Value, result: &Path, layer_name: &str) -> Res<()> {
    let before = pc.documents()?;
    let key = |d: &Value| (d["path"].clone(), d["name"].clone());
    let matches: Vec<usize> = before.iter().enumerate().filter(|(_, d)| key(d) == key(doc)).map(|(i, _)| i).collect();
    if matches.len() != 1 {
        return Err(format!("can't tell which tab '{}' is ({} tabs match)", doc["name"].as_str().unwrap_or("?"), matches.len()));
    }
    let src_idx = matches[0];
    pc.call("app.open", json!({ "path": result }))?;
    let tmp_idx = before.len();
    let tmp = pc.exec("document.inspect", json!({ "document": tmp_idx }))?;
    let file_name = result.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if tmp["name"].as_str() != Some(file_name.as_str()) {
        return Err(format!("the opened result is not at tab {tmp_idx}"));
    }
    let steps = (|| -> Res<()> {
        let target = match (tmp["width"].as_u64(), tmp["height"].as_u64()) {
            (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
            _ => return Err("the result has no size".into()),
        };
        let src = &before[src_idx];
        if (src["width"].as_u64(), src["height"].as_u64()) != (Some(target.0), Some(target.1)) {
            pc.exec("document.activate", json!({ "document": src_idx }))?;
            pc.exec("image.imageSize", json!({ "width": target.0, "height": target.1 }))?;
        }
        // Copy the result's layer into the document as it is (transparency included,
        // e.g. a background removal's cut-out); Apply Image is the fallback.
        let copied = pc.exec("layer.copyToDocument", json!({ "source": tmp_idx, "document": src_idx, "name": layer_name }));
        pc.exec("document.activate", json!({ "document": src_idx }))?;
        if let Err(e) = copied {
            crate::log(&format!("layer.copyToDocument failed ({e}); using Apply Image"));
            pc.exec("layer.new.layer", json!({ "name": layer_name }))?;
            pc.exec("image.applyImage", json!({ "source": { "document": tmp_idx, "layer": "merged" }, "blending": "normal" }))?;
        }
        Ok(())
    })();
    let closed = pc.exec("file.close", json!({ "document": tmp_idx, "save": "discard" }));
    crate::recent::request_cleanup(result); // keep the temporary file out of Open Recent
    steps?;
    closed.map(|_| ())
}

// ---------------------------------------------------------------- the filter's command

fn run_command(filter: &Filter, src: &Path, dst: &Path, values: &serde_json::Map<String, Value>) -> Res<()> {
    if !filter.command.exists() {
        return Err(format!("{} not found (\"command\" in {})", filter.command.display(), filter.file.display()));
    }
    let cwd = filter.command.parent().unwrap_or(Path::new("."));
    let args = filter.expand_args(src, dst, values);
    crate::log(&format!("{}: {} {}", filter.id, filter.command.display(), args.join(" ")));
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(&filter.command)
        .args(&args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| format!("can't start {} ({e})", filter.command.display()))?;

    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let parser = std::sync::Arc::new(std::sync::Mutex::new(BarParser { kind: filter.progress, compute_bars: 0, in_bar: false, best: 0.0 }));
    let readers: Vec<_> = [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
                           child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)]
        .into_iter()
        .flatten()
        .map(|stream| {
            let (lines, parser) = (lines.clone(), parser.clone());
            std::thread::spawn(move || pump(stream, &lines, &parser))
        })
        .collect();

    let t0 = Instant::now();
    let status = child.wait().map_err(|e| e.to_string())?;
    for r in readers {
        let _ = r.join();
    }
    crate::log(&format!("{}: exit {:?} after {:.1} s", filter.id, status.code(), t0.elapsed().as_secs_f64()));
    if !status.success() || !dst.exists() {
        let l = lines.lock().unwrap();
        let tail = l[l.len().saturating_sub(15)..].join("\n");
        let lower = tail.to_lowercase();
        let hint = if lower.contains("device lost") || lower.contains("out of memory") {
            "\nTry a lite model, a smaller --upscale-tile-size, or --backend cpu in this filter's args."
        } else {
            ""
        };
        return Err(format!("{} failed (exit {:?}):\n{tail}{hint}", filter.command.file_name().unwrap_or_default().to_string_lossy(), status.code()));
    }
    Ok(())
}

fn pump(mut s: Box<dyn Read + Send>, lines: &std::sync::Mutex<Vec<String>>, parser: &std::sync::Mutex<BarParser>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        while let Some(i) = buf.iter().position(|&b| b == b'\r' || b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).replace("\u{1b}[K", "");
            if !parser.lock().unwrap().feed(&text) && !text.trim().is_empty() {
                lines.lock().unwrap().push(text);
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    if !text.trim().is_empty() {
        lines.lock().unwrap().push(text);
    }
}

/// Turns sd-cli's redrawn `|<bar>| n/m - rate` lines into overall progress:
/// `#` bars load weights, then `=` bars compute: the VAE encode, then the tiled decode.
/// With `Progress::Percent`, lines ending in `NN.NN%` (ncnn-vulkan upscalers) instead.
struct BarParser {
    kind: crate::filters::Progress,
    compute_bars: u32,
    in_bar: bool,
    best: f64,
}

impl BarParser {
    /// Returns true if `line` was a progress line (it is then not kept as output).
    fn feed(&mut self, line: &str) -> bool {
        match self.kind {
            crate::filters::Progress::None => return false,
            crate::filters::Progress::Percent => return self.feed_percent(line),
            crate::filters::Progress::SdCli => {}
        }
        let t = line.trim_start();
        let Some(rest) = t.strip_prefix('|') else {
            self.in_bar = false;
            return false;
        };
        let Some(end) = rest.find('|') else { return false };
        let bar = &rest[..end];
        let after = rest[end + 1..].trim();
        let (counts, rate) = after.split_once('-').map(|(a, b)| (a.trim(), b.trim())).unwrap_or((after, ""));
        let Some((n, total)) = counts.split_once('/') else { return false };
        let (Ok(n), Ok(total)) = (n.trim().parse::<u64>(), total.trim().parse::<u64>()) else { return false };
        let (lo, hi, text) = if bar.contains('#') {
            let span = if self.compute_bars == 0 { (0.10, 0.18) } else { (0.30, 0.34) };
            (span.0, span.1, "Loading model weights".to_string())
        } else {
            if !self.in_bar {
                self.compute_bars += 1;
            }
            let mut text = if self.compute_bars == 1 { "Encoding image".to_string() } else { format!("Upscaling: tile {n} of {total}") };
            if !rate.is_empty() {
                text += &format!("  ({rate})");
            }
            if self.compute_bars == 1 { (0.18, 0.30, text) } else { (0.34, 0.97, text) }
        };
        self.in_bar = n < total;
        self.best = self.best.max(lo + (hi - lo) * n as f64 / total.max(1) as f64);
        progress(self.best, &text);
        true
    }
}

/// Startup sweep of the work folder: temporary PNGs and control tokens left by
/// PhotoCraft windows that crashed or were killed. Each name carries the process ID
/// that made it; only files whose process is gone are deleted.
pub fn remove_stale_temp_files() {
    fn alive(pid: u32) -> bool {
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn WaitForSingleObject(h: *mut std::ffi::c_void, ms: u32) -> u32;
            fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
        }
        unsafe {
            let h = OpenProcess(0x0010_0000 /* SYNCHRONIZE */, 0, pid);
            if h.is_null() {
                return false;
            }
            let running = WaitForSingleObject(h, 0) == 0x102; // WAIT_TIMEOUT
            CloseHandle(h);
            running
        }
    }
    let Ok(rd) = std::fs::read_dir(work_dir()) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // steppe_<time>_<pid>_in.png / _out.png, control-<pid>.token
        let pid = if let Some(rest) = name.strip_prefix("steppe_").and_then(|r| r.strip_suffix(".png")) {
            rest.split('_').nth(1).and_then(|p| p.parse::<u32>().ok())
        } else if let Some(rest) = name.strip_prefix("control-").and_then(|r| r.strip_suffix(".token")) {
            rest.parse::<u32>().ok()
        } else {
            None
        };
        if let Some(pid) = pid {
            if pid != std::process::id() && !alive(pid) {
                match std::fs::remove_file(e.path()) {
                    Ok(()) => crate::log(&format!("removed leftover temporary file {name}")),
                    Err(err) => crate::log(&format!("could not remove leftover {name} ({err})")),
                }
            }
        }
    }
}

impl BarParser {
    /// `12.50%` (alone on a line, as the ncnn-vulkan tools print it) -> 10..97 % overall.
    fn feed_percent(&mut self, line: &str) -> bool {
        let t = line.trim();
        let Some(num) = t.strip_suffix('%') else { return false };
        let Ok(p) = num.trim().parse::<f64>() else { return false };
        if !(0.0..=100.0).contains(&p) {
            return false;
        }
        self.best = self.best.max(0.10 + 0.87 * p / 100.0);
        progress(self.best, &format!("Upscaling: {p:.0}%"));
        true
    }
}
