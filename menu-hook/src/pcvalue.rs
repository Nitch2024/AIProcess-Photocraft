//! Reads a PhotoCraft `serde_json::Value` (the parameters a command receives) out of
//! PhotoCraft's memory into our own `serde_json::Value`.
//!
//! Layout in PhotoCraft's build (serde_json 1.0.154, no preserve_order), 32 bytes:
//!   +0  u8 tag: 0 Null, 1 Bool (u8 at +1), 2 Number, 3 String, 4 Array, 5 Object
//!   Number: +8 u64 kind (0 PosInt u64, 1 NegInt i64, 2 Float f64), +0x10 the value
//!   String: +8 String { cap, ptr, len };  Array: +8 Vec<Value> { cap, ptr, len }
//!   Object: +8 BTreeMap { root, height, length }
//! BTreeMap<String, Value> node (B = 6, up to 11 entries): values at +0 (11 x 0x20),
//! keys at +0x168 (11 x 0x18), len u16 at +0x272, children at +0x278 (internal nodes).
//! Every read is a safe copy (jobs::read_bytes); anything unexpected gives None.

use serde_json::{Map, Number, Value};

const VAL: usize = 0x20;
const KEYS: usize = 0x168;
const KEY: usize = 0x18;
const LEN: usize = 0x272;
const EDGES: usize = 0x278;
const CAP: usize = 11;

fn u64_at(a: usize) -> Option<u64> {
    let b = crate::jobs::read_bytes(a, 8)?;
    Some(u64::from_le_bytes(b.try_into().ok()?))
}

fn string_at(a: usize) -> Option<String> {
    String::from_utf8(crate::jobs::string_at(a)?).ok()
}

pub fn read(addr: usize) -> Option<Value> {
    read_depth(addr, 0)
}

fn read_depth(a: usize, depth: u32) -> Option<Value> {
    if depth > 16 {
        return None;
    }
    let tag = crate::jobs::read_bytes(a, 2)?;
    Some(match tag[0] {
        0 => Value::Null,
        1 => Value::Bool(tag[1] != 0),
        2 => {
            let (kind, raw) = (u64_at(a + 8)?, u64_at(a + 0x10)?);
            Value::Number(match kind {
                0 => Number::from(raw),
                1 => Number::from(raw as i64),
                2 => Number::from_f64(f64::from_bits(raw))?,
                _ => return None,
            })
        }
        3 => Value::String(string_at(a + 8)?),
        4 => {
            let (_, ptr, len) = crate::jobs::read_header(a + 8)?;
            if len > 4096 {
                return None;
            }
            Value::Array((0..len).map(|i| read_depth(ptr + i * VAL, depth + 1)).collect::<Option<_>>()?)
        }
        5 => {
            let (root, height, len) = crate::jobs::read_header(a + 8)?;
            let mut map = Map::new();
            if len > 0 {
                if root == 0 || height > 8 {
                    return None;
                }
                walk(root, height, &mut map, depth)?;
            }
            if map.len() != len {
                return None;
            }
            Value::Object(map)
        }
        _ => return None,
    })
}

/// In-order walk of a BTreeMap node.
fn walk(node: usize, height: usize, map: &mut Map<String, Value>, depth: u32) -> Option<()> {
    let n = crate::jobs::read_bytes(node + LEN, 2)?;
    let n = u16::from_le_bytes([n[0], n[1]]) as usize;
    if n > CAP {
        return None;
    }
    for i in 0..=n {
        if height > 0 {
            let child = u64_at(node + EDGES + i * 8)? as usize;
            walk(child, height - 1, map, depth)?;
        }
        if i < n {
            let k = string_at(node + KEYS + i * KEY)?;
            let v = read_depth(node + i * VAL, depth + 1)?;
            map.insert(k, v);
        }
    }
    Some(())
}
