//! Finds the code and data this DLL needs inside photocraft.exe at load time,
//! so it keeps working when PhotoCraft is rebuilt and things move around.
//!
//! Everything is anchored on things that rarely change between builds: user-visible
//! strings, the shape of the code that uses them, and Rust's closure vtables. No
//! address or struct offset is hard-coded; each target must be found exactly once.

use std::ops::Range;

pub struct Image {
    pub base: usize,
    text: Range<usize>, // RVA range of executable code
    data: Vec<Range<usize>>, // RVA ranges of read-only / data sections
    /// RVA ranges of writable sections (statics live there).
    pub rw: Vec<Range<usize>>,
    pdata: &'static [[u32; 3]], // RUNTIME_FUNCTION { begin, end, unwind }
    leas: std::cell::OnceCell<Vec<(u32, u32)>>,
}

/// What `locate()` found. RVAs are relative to `Image::base`.
pub struct Found {
    /// fn plugin_commands() -> Vec<CommandDesc>: the plug-in crate's menu command list.
    pub registry_fn: usize,
    /// Per-frame UI function taking `&mut App` in rcx (draws the job overlay).
    pub frame_fn: Option<usize>,
    /// PhotoCraft's allocator, `alloc(size, align) -> ptr` (its Rust global allocator).
    pub alloc_fn: usize,
    /// Candidate (offset of the status bar `String` in App, offset of the flag cleared
    /// with it). Narrowed to one at runtime against the real App (jobs.rs).
    pub status: Option<Vec<(usize, usize)>>,
    /// Why frame_fn/status are missing, if they are.
    pub status_problem: Option<String>,
}

unsafe fn rd<T: Copy>(a: usize) -> T {
    std::ptr::read_unaligned(a as *const T)
}

impl Image {
    pub unsafe fn current(base: usize) -> Result<Image, String> {
        let pe = base + rd::<u32>(base + 0x3c) as usize;
        if rd::<u32>(pe) != 0x4550 {
            return Err("not a PE image".into());
        }
        let nsec = rd::<u16>(pe + 6) as usize;
        let opt = pe + 24;
        let opt_size = rd::<u16>(pe + 20) as usize;
        // IMAGE_DIRECTORY_ENTRY_EXCEPTION = 3, data directories start at opt+112 (PE32+)
        let exc_rva = rd::<u32>(opt + 112 + 3 * 8) as usize;
        let exc_size = rd::<u32>(opt + 112 + 3 * 8 + 4) as usize;
        let mut text = 0..0;
        let mut data = Vec::new();
        let mut rw = Vec::new();
        for i in 0..nsec {
            let sh = opt + opt_size + i * 40;
            let vsize = rd::<u32>(sh + 8) as usize;
            let va = rd::<u32>(sh + 12) as usize;
            let ch = rd::<u32>(sh + 36);
            if ch & 0x2000_0000 != 0 {
                // IMAGE_SCN_MEM_EXECUTE: take the biggest one
                if vsize > text.len() {
                    text = va..va + vsize;
                }
            } else if ch & 0x4000_0000 != 0 && ch & 0x0200_0000 == 0 {
                // readable, not discardable
                data.push(va..va + vsize);
                if ch & 0x8000_0000 != 0 {
                    rw.push(va..va + vsize);
                }
            }
        }
        if text.is_empty() || exc_size == 0 {
            return Err("no code section or exception directory".into());
        }
        let pdata = std::slice::from_raw_parts((base + exc_rva) as *const [u32; 3], exc_size / 12);
        Ok(Image { base, text, data, rw, pdata, leas: Default::default() })
    }

    fn bytes(&self, r: &Range<usize>) -> &'static [u8] {
        unsafe { std::slice::from_raw_parts((self.base + r.start) as *const u8, r.len()) }
    }

    /// Every RVA in data sections where `needle` occurs.
    pub fn find_data(&self, needle: &[u8]) -> Vec<usize> {
        let mut out = Vec::new();
        for r in &self.data {
            let b = self.bytes(r);
            let first = needle[0];
            let mut i = 0;
            while i + needle.len() <= b.len() {
                match b[i..b.len() - needle.len() + 1].iter().position(|&c| c == first) {
                    None => break,
                    Some(p) => {
                        i += p;
                        if &b[i..i + needle.len()] == needle {
                            out.push(r.start + i);
                        }
                        i += 1;
                    }
                }
            }
        }
        out
    }

    /// Every `lea r64, [rip+disp32]` in the code as (target RVA, instruction RVA),
    /// sorted by target. Built once (one pass over the code section).
    fn lea_index(&self) -> &Vec<(u32, u32)> {
        self.leas.get_or_init(|| {
            let t = self.bytes(&self.text);
            let mut v = Vec::with_capacity(1 << 20);
            let mut i = 0;
            while i + 7 <= t.len() {
                // find the next 0x8d byte, then check REX before it
                match t[i + 1..].iter().position(|&c| c == 0x8d) {
                    None => break,
                    Some(p) => i += p,
                }
                if (t[i] == 0x48 || t[i] == 0x4c) && i + 7 <= t.len() && t[i + 2] & 0xc7 == 0x05 {
                    let disp = i32::from_le_bytes([t[i + 3], t[i + 4], t[i + 5], t[i + 6]]) as isize;
                    let tgt = (self.text.start + i + 7) as isize + disp;
                    if tgt > 0 && tgt < u32::MAX as isize {
                        v.push((tgt as u32, (self.text.start + i) as u32));
                    }
                }
                i += 1;
            }
            v.sort_unstable();
            v
        })
    }

    /// RVAs of `lea r64, [rip+disp32]` instructions pointing at any of `targets`.
    pub fn lea_refs(&self, targets: &[usize]) -> Vec<usize> {
        let idx = self.lea_index();
        let mut out = Vec::new();
        for &t in targets {
            let t = t as u32;
            let mut k = idx.partition_point(|e| e.0 < t);
            while k < idx.len() && idx[k].0 == t {
                out.push(idx[k].1 as usize);
                k += 1;
            }
        }
        out
    }

    /// The function (start..end RVA) containing `rva`, following chained unwind info
    /// back to the primary entry so split functions resolve to their real start.
    pub fn func_of(&self, rva: usize) -> Option<Range<usize>> {
        let i = self.pdata.partition_point(|e| e[0] as usize <= rva).checked_sub(1)?;
        let mut e = self.pdata[i];
        if !(e[0] as usize <= rva && rva < e[1] as usize) {
            return None;
        }
        let end = e[1] as usize;
        for _ in 0..8 {
            let ui = self.base + (e[2] & !1) as usize; // low bit set = indirect entry
            if e[2] & 1 != 0 {
                return None;
            }
            let flags = unsafe { rd::<u8>(ui) } >> 3;
            if flags & 0x4 == 0 {
                return Some(e[0] as usize..end);
            }
            let codes = unsafe { rd::<u8>(ui + 2) } as usize;
            let chained = ui + 4 + ((codes + 1) & !1) * 2;
            e = unsafe { rd::<[u32; 3]>(chained) };
        }
        None
    }

    /// Distinct functions containing the given instruction RVAs.
    pub fn funcs_of(&self, rvas: &[usize]) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for &r in rvas {
            if let Some(f) = self.func_of(r) {
                if !out.contains(&f) {
                    out.push(f);
                }
            }
        }
        out
    }

    /// Does any `[rip+disp32]` operand inside `f` point into one of `ranges`?
    /// (Checks every 4-byte window as a disp32 ending an instruction; good enough
    /// as a filter, never used alone.)
    pub fn refers_to(&self, f: &Range<usize>, ranges: &[Range<usize>]) -> bool {
        let code = self.bytes(f);
        for j in 0..code.len().saturating_sub(4) {
            let disp = i32::from_le_bytes([code[j], code[j + 1], code[j + 2], code[j + 3]]) as isize;
            let tgt = (f.start + j + 4) as isize + disp;
            if tgt > 0 && ranges.iter().any(|r| r.contains(&(tgt as usize))) {
                return true;
            }
        }
        false
    }

    /// Data RVAs holding an absolute pointer to `rva` (vtable slots).
    pub fn pointer_slots(&self, rva: usize) -> Vec<usize> {
        let want = ((self.base + rva) as u64).to_le_bytes();
        let mut out = Vec::new();
        for r in &self.data {
            let b = self.bytes(r);
            let mut i = (8 - r.start % 8) % 8;
            while i + 8 <= b.len() {
                if b[i..i + 8] == want {
                    out.push(r.start + i);
                }
                i += 8;
            }
        }
        out
    }

    /// Functions that build a `Box<dyn FnOnce>` whose call_once is `callee`:
    /// a vtable { drop, size, align, call_once } holds `callee`, and the builder
    /// loads the vtable's address with `lea`.
    pub fn closure_builders(&self, callee: usize) -> Vec<Range<usize>> {
        let mut headers = Vec::new();
        // `callee` is call_once (FnOnce vtable, slot 3), call_mut (slot 4) or call
        // (slot 5) depending on how the closure was boxed (PhotoCraft 0.24 uses Fn).
        for slot in self.pointer_slots(callee) {
            for back in [0x18, 0x20, 0x28] {
                let Some(h) = slot.checked_sub(back) else { continue };
                let (size, align) = unsafe { (rd::<u64>(self.base + h + 8), rd::<u64>(self.base + h + 16)) };
                if size < 0x10000 && matches!(align, 1 | 2 | 4 | 8 | 16) && !headers.contains(&h) {
                    headers.push(h);
                }
            }
        }
        self.funcs_of(&self.lea_refs(&headers))
    }

    /// Functions with a direct `call rel32` to `target`.
    pub fn direct_callers(&self, target: usize) -> Vec<Range<usize>> {
        let t = self.bytes(&self.text);
        let mut sites = Vec::new();
        for i in 0..t.len().saturating_sub(5) {
            if t[i] == 0xe8 {
                let d = i32::from_le_bytes([t[i + 1], t[i + 2], t[i + 3], t[i + 4]]) as isize;
                if (self.text.start + i + 5) as isize + d == target as isize {
                    sites.push(self.text.start + i);
                }
            }
        }
        self.funcs_of(&sites)
    }

    pub fn code(&self, f: &Range<usize>) -> &'static [u8] {
        self.bytes(f)
    }
}

/// Length of the whole instructions at the start of `code` covering >= 14 bytes,
/// if they are all ones we can relocate verbatim (pushes, stack setup, reg moves).
pub fn prologue_len(code: &[u8]) -> Option<usize> {
    let mut off = 0;
    while off < 14 {
        let b = *code.get(off)?;
        let n = |i: usize| code.get(off + i).copied().unwrap_or(0);
        let len = match b {
            0x50..=0x57 => 1,                                    // push r
            0xb8..=0xbf => 5,                                    // mov r32, imm32
            0x31 | 0x33 | 0x89 | 0x8b if n(1) >= 0xc0 => 2,      // xor/mov r, r
            0x40..=0x4f => {
                let w = b & 8 != 0;
                match n(1) {
                    0x50..=0x57 if b == 0x41 => 2,               // push r8-r15
                    0x83 if w && n(2) == 0xec => 4,              // sub rsp, imm8
                    0x81 if w && n(2) == 0xec => 7,              // sub rsp, imm32
                    0x89 | 0x8b | 0x31 | 0x33 if n(2) >= 0xc0 => 3, // mov/xor r, r
                    0x8d if n(2) & 0xc7 == 0x44 && n(3) == 0x24 => 5, // lea r, [rsp+imm8]
                    0x8d if n(2) & 0xc7 == 0x84 && n(3) == 0x24 => 8, // lea r, [rsp+imm32]
                    0xb8..=0xbf if w => 10,                      // mov r64, imm64
                    0xb8..=0xbf => 6,                            // mov r32, imm32 (r8d-r15d)
                    0xc7 if n(2) >= 0xc0 => 7,                   // mov r, imm32
                    _ => return None,
                }
            }
            _ => return None,
        };
        off += len;
    }
    Some(off)
}

fn one<T: Clone + std::fmt::Debug>(v: Vec<T>, what: &str) -> Result<T, String> {
    match v.len() {
        1 => Ok(v[0].clone()),
        0 => Err(format!("could not find {what}")),
        n => Err(format!("found {n} candidates for {what}")),
    }
}

fn ranges(starts: &[usize], len: usize) -> Vec<Range<usize>> {
    starts.iter().map(|&s| s..s + len).collect()
}

pub unsafe fn locate(img: &Image) -> Result<Found, String> {
    // 1. Plug-in command list: the one function that loads both the "plugin.list"
    //    and "plugin.reload" command ids (packed strings: "plugin.listList Plug-ins").
    // STEPPE_SIMULATE_MISMATCH=1 pretends the anchor string is gone (tests the
    // "PhotoCraft changed too much" path without another PhotoCraft build).
    let list = if std::env::var_os("STEPPE_SIMULATE_MISMATCH").is_some() {
        Vec::new()
    } else {
        img.find_data(b"plugin.listList Plug-ins")
    };
    let reload = img.find_data(b"plugin.reloadReload Plug-ins");
    let cands: Vec<_> = img
        .funcs_of(&img.lea_refs(&list))
        .into_iter()
        .filter(|f| img.refers_to(f, &ranges(&reload, 13)))
        .collect();
    let registry = one(cands, "the plug-in command list")?;
    prologue_len(img.code(&registry)).ok_or("the plug-in command list starts with unexpected code")?;

    // 1b. PhotoCraft's allocator: the command list allocates its Vec first,
    //    `mov ecx, size; mov edx, 8; call alloc`. Memory handed to PhotoCraft must come
    //    from it (0.24 uses mimalloc, not the Windows heap).
    let code = img.code(&registry);
    let alloc_fn = (0..code.len().saturating_sub(15))
        .find(|&i| code[i] == 0xb9 && code[i + 5..i + 11] == [0xba, 8, 0, 0, 0, 0xe8])
        .map(|i| (registry.start as i64 + i as i64 + 15 + i32::from_le_bytes(code[i + 11..i + 15].try_into().unwrap()) as i64) as usize)
        .ok_or("could not find PhotoCraft's allocator")?;
    let mut found = Found { registry_fn: registry.start, alloc_fn, frame_fn: None, status: None, status_problem: None };
    match locate_status(img) {
        Ok((frame, status)) => {
            found.frame_fn = Some(frame);
            found.status = Some(status);
        }
        Err(e) => found.status_problem = Some(e),
    }
    Ok(found)
}

unsafe fn locate_status(img: &Image) -> Result<(usize, Vec<(usize, usize)>), String> {
    // 2. Per-frame job overlay: "Working…" is drawn by a closure (call_once F1);
    //    F1 is boxed by F2, itself a closure boxed by the overlay function, which is
    //    the only one of those that also looks at "file.automate.batch" jobs.
    let working = img.find_data("Working\u{2026}".as_bytes());
    let batch = img.find_data(b"file.automate.batch");
    //    PhotoCraft 0.24 dropped the batch check there; then the chain must lead to a
    //    single function.
    let mut chain = Vec::new();
    for f1 in img.funcs_of(&img.lea_refs(&working)) {
        for f2 in img.closure_builders(f1.start) {
            // 0.24.1 calls F2 directly instead of boxing it.
            let mut outer = img.closure_builders(f2.start);
            if outer.is_empty() {
                outer = img.direct_callers(f2.start);
            }
            for f3 in outer {
                if !chain.contains(&f3) {
                    chain.push(f3);
                }
            }
        }
    }
    let with_batch: Vec<_> = chain.iter().filter(|f| img.refers_to(f, &ranges(&batch, 19))).cloned().collect();
    let overlay = if with_batch.is_empty() { chain } else { with_batch };
    let overlay = one(overlay, "the per-frame job overlay")?;
    prologue_len(img.code(&overlay)).ok_or("the job overlay starts with unexpected code")?;

    // 3. Status bar String: where "Opened {name}" is reported, PhotoCraft stores the
    //    new String with three 8-byte moves to [app+X], [app+X+8], [app+X+16] and
    //    clears a byte flag right after: `mov byte [app+Y], 0`.
    let opened = img.find_data(b"Opened {name}");
    let mut offsets = Vec::new();
    for f in img.funcs_of(&img.lea_refs(&opened)) {
        let c = img.code(&f);
        for i in 0..c.len().saturating_sub(30) {
            let store = |k: usize| -> Option<(u8, u8, i32)> {
                let (rex, op, m) = (c[k], c[k + 1], c[k + 2]);
                // REX.W mov [base+disp32], reg   (mod=10, rm != 100 (no SIB))
                if rex & 0xf8 == 0x48 && op == 0x89 && m >> 6 == 2 && m & 7 != 4 {
                    Some((rex & 1, m & 7, i32::from_le_bytes([c[k + 3], c[k + 4], c[k + 5], c[k + 6]])))
                } else {
                    None
                }
            };
            let (Some(a), Some(b), Some(d)) = (store(i), store(i + 7), store(i + 14)) else { continue };
            if (a.0, a.1) != (b.0, b.1) || (a.0, a.1) != (d.0, d.1) || b.2 != a.2 + 8 || d.2 != a.2 + 16 {
                continue;
            }
            // mov byte [same base + disp32], 0   ([41] C6 /0 disp32 00)
            let k = i + 21;
            let (pre, k) = if c[k] & 0xf0 == 0x40 { (c[k] & 1, k + 1) } else { (0, k) };
            if c[k] == 0xc6 && c[k + 1] >> 6 == 2 && c[k + 1] & 0x38 == 0 && c[k + 1] & 7 == a.1 && pre == a.0 && c[k + 6] == 0 {
                let flag = i32::from_le_bytes([c[k + 2], c[k + 3], c[k + 4], c[k + 5]]);
                if a.2 > 0 && flag > 0 && !offsets.contains(&(a.2 as usize, flag as usize)) {
                    offsets.push((a.2 as usize, flag as usize));
                }
            }
        }
    }
    // Dialogs store their own messages the same way, so several can match here;
    // jobs.rs keeps the one that is a live String in the App the overlay receives.
    if offsets.is_empty() || offsets.len() > 16 {
        return Err(format!("could not find the status bar text ({} candidates)", offsets.len()));
    }
    Ok((overlay.start, offsets))
}
