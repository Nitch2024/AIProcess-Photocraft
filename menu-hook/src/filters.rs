//! Filters defined as data: one JSON file per menu entry (one tool, its options, the
//! scale among them), in `plugins\steppe\*.json` next to photocraft.exe, listed in
//! file-name order. Its options are shown in PhotoCraft's own dialog (see plugins.rs).
//!
//! ```json
//! {
//!   "label": "Real-CUGAN",
//!   "description": "Anime-style upscaler",          // optional
//!   "menu": "AI Upscale",                           // optional: the Filter submenu (default AI Upscale)
//!   "submenu": "More",                              // optional: Filter > AI Upscale > More > label
//!   "layerName": "Real-CUGAN",                      // optional: result layer name (default the label)
//!   "command": "realcugan/realcugan-ncnn-vulkan.exe", // absolute, or relative to plugins\steppe
//!   "args": ["-i", "{input}", "-o", "{output}", "-s", "{scale}", "-m", "{model}", "-n", "{denoise}"],
//!   "progress": "percent",                          // "sd-cli", "percent" (NN.NN% lines) or "none"
//!   "options": {                                    // dialog controls, in this order
//!     "scale":   {"type": "choice", "default": "x2", "choices": {"x2": "2", "x3": "3"}},
//!     "model":   {"type": "choice", "default": "Standard", "choices": {"Standard": "models-se", "Pro": "models-pro"}},
//!     "denoise": {"type": "choice", "default": "None",
//!                 "choices": {"None": {"value": "0", "file": "no-denoise"}}},
//!     "testTimeAugmentation": {"type": "bool", "default": false, "args": ["-x"]},
//!     "tileSize": {"type": "int", "min": 0, "max": 2048, "default": 0, "showInLayerName": false}
//!   },
//!   "requires": ["{command_dir}/{model}/up{scale}x-{denoise.file}.bin"]   // optional
//! }
//! ```
//! The document is resized to the size of the PNG the command writes.
//! Placeholders in args and requires: {input} (PNG of the flattened document), {output}
//! (PNG the command must write), {command_dir}, {filter_dir}, and per option {Name}
//! (a choice's value, a number, or true/false) and {Name.field} (a field of an object
//! choice value). Placeholders nest: {model.x{scale}} is {model.x2} at scale 2 (and is
//! left as it is, so a "requires" path is missing, if the model has no x2 field). An argument that is exactly "{Name}" for a choice whose value is a
//! list expands to those arguments. A bool option appends its "args" when ticked.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Most menu entries supported (one fixed handler function per slot, see lib.rs).
pub const MAX_FILTERS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// No progress output: show the start and the end only.
    None,
    /// sd-cli's `|bar| n/m` lines.
    SdCli,
    /// Lines ending in a percentage, like `12.50%` (the ncnn-vulkan upscalers).
    Percent,
}

#[derive(Debug, Clone)]
pub enum OptKind {
    /// (label, value) in order; value is a string, a list of strings, or an object.
    Choice(Vec<(String, Value)>),
    Bool { args: Vec<String> },
    Int { min: i64, max: i64 },
    Number { min: f64, max: f64 },
}

#[derive(Debug, Clone)]
pub struct Opt {
    pub name: String,
    pub kind: OptKind,
    pub default: Value,
    /// Include a choice's label in the result layer's name (default true).
    pub in_layer_name: bool,
}

#[derive(Debug, Clone)]
pub struct Filter {
    /// Id in PhotoCraft: "steppe.<file stem>" (command and plug-in).
    pub id: String,
    pub label: String,
    /// Start of the result layer's name ("layerName", default the label).
    pub layer_name: String,
    /// Menu text: the label with "…" (it opens a dialog).
    pub menu_label: String,
    pub description: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub progress: Progress,
    /// The Filter submenu the entry goes in ("menu", default "AI Upscale").
    pub menu: String,
    /// Optional third menu level: Filter > <menu> > <submenu> > <label>.
    pub submenu: Option<String>,
    pub options: Vec<Opt>,
    pub requires: Vec<String>,
    pub file: PathBuf,
}

/// The labels a dialog offers for each choice option, in the entry's order.
pub type Lists = Vec<(String, Vec<String>)>;

static FILTERS: OnceLock<Vec<Filter>> = OnceLock::new();

pub fn all() -> &'static [Filter] {
    FILTERS.get().map(|v| v.as_slice()).unwrap_or(&[])
}

pub fn filters_dir(dll_dir: Option<&Path>) -> Option<PathBuf> {
    dll_dir.map(|d| d.join("plugins").join("steppe"))
}

/// Reads every filter file once; returns the problems found (shown to the user).
pub fn load(dll_dir: Option<&Path>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut out = Vec::new();
    let Some(dir) = filters_dir(dll_dir) else { return problems };
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().map_or(false, |x| x.eq_ignore_ascii_case("json"))).collect(),
        Err(_) => {
            problems.push(format!("no plug-in folder at {}", dir.display()));
            Vec::new()
        }
    };
    files.sort();
    for f in files {
        match parse(&f) {
            Ok(filter) if out.len() < MAX_FILTERS => out.push(filter),
            Ok(_) => problems.push(format!("{}: more than {MAX_FILTERS} filters; ignored", f.display())),
            Err(e) => problems.push(format!("{}: {e}", f.file_name().unwrap_or_default().to_string_lossy())),
        }
    }
    crate::log(&format!("filters: {} loaded from {}", out.len(), dir.display()));
    let _ = FILTERS.set(out);
    problems
}

fn strings(v: &Value, what: &str) -> Result<Vec<String>, String> {
    match v {
        Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from).ok_or(format!("{what} must be strings"))).collect(),
        Value::Null => Ok(Vec::new()),
        _ => Err(format!("{what} must be a list of strings")),
    }
}

/// PhotoCraft accepts parameter names made of letters, digits and '_' (it shows them with
/// the first letter capitalized and a space before each other capital: "tileSize" reads
/// "Tile Size"; choice labels get the same treatment, so "SE" would read "S E").
fn check_name(n: &str) -> Result<(), String> {
    let ok = !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok { Ok(()) } else { Err(format!("option name {n:?}: use 1-64 letters, digits or '_' (camelCase reads best)")) }
}

fn check_label(l: &str) -> Result<(), String> {
    if l.trim().is_empty() || l.len() > 64 || l.contains('|') || l.contains('"') {
        Err(format!("choice {l:?}: use 1-64 characters, no | or \""))
    } else {
        Ok(())
    }
}

fn parse_opt(name: &str, v: &Value) -> Result<Opt, String> {
    check_name(name)?;
    let num = |k: &str| v[k].as_f64().ok_or(format!("option {name}: missing \"{k}\""));
    let (kind, default) = match v["type"].as_str().unwrap_or("") {
        "choice" => {
            let choices: Vec<(String, Value)> = match &v["choices"] {
                Value::Object(m) => m.iter().map(|(k, x)| (k.clone(), x.clone())).collect(),
                Value::Array(a) => a
                    .iter()
                    .map(|x| x.as_str().map(|s| (s.to_string(), json!(s))).ok_or(format!("option {name}: choices must be strings")))
                    .collect::<Result<_, _>>()?,
                _ => return Err(format!("option {name}: \"choices\" must be an object or a list")),
            };
            if choices.is_empty() || choices.len() > 64 {
                return Err(format!("option {name}: 1-64 choices"));
            }
            for (l, _) in &choices {
                check_label(l)?;
            }
            let default = v["default"].as_str().map(String::from).unwrap_or(choices[0].0.clone());
            if !choices.iter().any(|(l, _)| *l == default) {
                return Err(format!("option {name}: default {default:?} is not one of the choices"));
            }
            (OptKind::Choice(choices), json!(default))
        }
        "bool" => (OptKind::Bool { args: strings(&v["args"], "\"args\"")? }, json!(v["default"].as_bool().unwrap_or(false))),
        "int" => {
            let (min, max) = (num("min")? as i64, num("max")? as i64);
            if min > max {
                return Err(format!("option {name}: min > max"));
            }
            (OptKind::Int { min, max }, json!(v["default"].as_i64().unwrap_or(min).clamp(min, max)))
        }
        "number" => {
            let (min, max) = (num("min")?, num("max")?);
            if !(min <= max) {
                return Err(format!("option {name}: min > max"));
            }
            (OptKind::Number { min, max }, json!(v["default"].as_f64().unwrap_or(min).clamp(min, max)))
        }
        other => return Err(format!("option {name}: unknown type {other:?} (choice, bool, int or number)")),
    };
    Ok(Opt { name: name.to_string(), kind, default, in_layer_name: v["showInLayerName"].as_bool().unwrap_or(true) })
}

fn parse(file: &Path) -> Result<Filter, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("not valid JSON ({e})"))?;
    let dir = file.parent().unwrap_or(Path::new("."));
    let label = v["label"].as_str().filter(|s| !s.trim().is_empty()).ok_or("missing \"label\"")?.trim().to_string();
    if label.len() > 64 || label.contains('"') {
        return Err("\"label\" must be 1-64 characters without \"".into());
    }
    let mut command = PathBuf::from(v["command"].as_str().ok_or("missing \"command\"")?);
    if command.is_relative() {
        command = dir.join(command);
    }
    let args = strings(&v["args"], "\"args\"")?;
    if !args.iter().any(|a| a.contains("{input}")) || !args.iter().any(|a| a.contains("{output}")) {
        return Err("\"args\" must use {input} and {output}".into());
    }
    let progress = match v["progress"].as_str().unwrap_or("none") {
        "sd-cli" => Progress::SdCli,
        "percent" => Progress::Percent,
        "none" => Progress::None,
        other => return Err(format!("unknown \"progress\": {other:?} (use \"sd-cli\", \"percent\" or \"none\")")),
    };
    let submenu = match &v["submenu"] {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Null => None,
        _ => return Err("\"submenu\" must be a non-empty string".into()),
    };
    let menu = match &v["menu"] {
        Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
        Value::Null => "AI Upscale".to_string(),
        _ => return Err("\"menu\" must be a non-empty string".into()),
    };
    let options = match &v["options"] {
        Value::Object(m) => m.iter().map(|(k, o)| parse_opt(k, o)).collect::<Result<Vec<_>, _>>()?,
        Value::Null => Vec::new(),
        _ => return Err("\"options\" must be an object".into()),
    };
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let id: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    Ok(Filter {
        id: format!("steppe.{id}"),
        menu_label: format!("{label}\u{2026}"),
        layer_name: v["layerName"].as_str().map(String::from).unwrap_or_else(|| label.clone()),
        label,
        description: v["description"].as_str().unwrap_or("").chars().take(200).collect(),
        command,
        args,
        progress,
        menu,
        submenu,
        options,
        requires: strings(&v["requires"], "\"requires\"")?,
        file: file.to_path_buf(),
    })
}

impl Filter {
    /// The PhotoCraft plug-in manifest describing this filter's dialog, its choices
    /// limited to `lists` (each list's first label is its default, so PhotoCraft keeps
    /// the list's order).
    pub fn manifest(&self, lists: &Lists) -> String {
        let mut params = Map::new();
        for o in &self.options {
            let spec = match &o.kind {
                OptKind::Choice(c) => {
                    let labels = lists.iter().find(|(n, _)| *n == o.name).map(|(_, l)| l.clone()).unwrap_or_else(|| c.iter().map(|(l, _)| l.clone()).collect());
                    json!({"type": "choice", "options": labels, "default": labels[0]})
                }
                OptKind::Bool { .. } => json!({"type": "bool", "default": o.default}),
                OptKind::Int { min, max } => json!({"type": "int", "min": min, "max": max, "default": o.default}),
                OptKind::Number { min, max } => json!({"type": "number", "min": min, "max": max, "default": o.default}),
            };
            params.insert(o.name.clone(), spec);
        }
        json!({
            "id": self.id, "name": self.label, "version": "1", "kind": "filter",
            "description": self.description, "author": "Steppe", "params": params,
            "overlap": 0, "area": "content"
        })
        .to_string()
    }

    /// PhotoCraft's dialog spec (a JSON object string: choice name -> "a|b|c") with every
    /// choice listed in this entry's order. None if the spec isn't in that form.
    pub fn dialog_spec(&self, spec: &str, lists: &Lists) -> Option<String> {
        let mut v: Map<String, Value> = serde_json::from_str(spec).ok()?;
        for (name, list) in lists {
            if v.get(name).map_or(false, Value::is_string) {
                v.insert(name.clone(), Value::String(list.join("|")));
            }
        }
        Some(Value::Object(v).to_string())
    }

    /// The choices to offer given the ones made (`state`): each choice option, in order,
    /// keeps the labels that some combination of the options after it can run with
    /// (the earlier ones as chosen), judged by "requires". So a model without a file
    /// at the chosen scale isn't offered. Returns the lists and `state` completed with
    /// defaults, each choice moved to its list's first label if its list lacks it. An
    /// option none of whose labels can run (nothing downloaded) keeps all of them.
    pub fn allowed(&self, state: &Map<String, Value>) -> (Lists, Map<String, Value>) {
        let mut st = Map::new();
        for o in &self.options {
            st.insert(o.name.clone(), state.get(&o.name).filter(|v| !v.is_null()).cloned().unwrap_or(o.default.clone()));
        }
        let choices: Vec<(String, Vec<String>)> = self
            .options
            .iter()
            .filter_map(|o| match &o.kind {
                OptKind::Choice(c) => Some((o.name.clone(), c.iter().map(|(l, _)| l.clone()).collect())),
                _ => None,
            })
            .collect();
        let mut lists = Vec::new();
        for (i, (name, all)) in choices.iter().enumerate() {
            let ok: Vec<String> = if self.requires.is_empty() {
                all.clone()
            } else {
                all.iter()
                    .filter(|l| {
                        let mut s = st.clone();
                        s.insert(name.clone(), json!(l));
                        self.completes(&choices[i + 1..], &mut s)
                    })
                    .cloned()
                    .collect()
            };
            let ok = if ok.is_empty() { all.clone() } else { ok };
            if !st[name].as_str().map_or(false, |v| ok.iter().any(|l| l == v)) {
                st.insert(name.clone(), json!(ok[0]));
            }
            lists.push((name.clone(), ok));
        }
        (lists, st)
    }

    /// Whether some labels of the `rest` choice options make `s` runnable.
    fn completes(&self, rest: &[(String, Vec<String>)], s: &mut Map<String, Value>) -> bool {
        let Some(((name, all), rest)) = rest.split_first() else {
            return self.values(&Value::Object(s.clone())).map_or(false, |v| self.missing_files(&v).is_empty());
        };
        let keep = s[name].clone();
        let found = all.iter().any(|l| {
            s.insert(name.clone(), json!(l));
            self.completes(rest, s)
        });
        s.insert(name.clone(), keep);
        found
    }

    /// The chosen values (from the dialog), checked and completed with defaults.
    pub fn values(&self, chosen: &Value) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for o in &self.options {
            let v = chosen.get(&o.name).filter(|v| !v.is_null()).unwrap_or(&o.default);
            let ok = match &o.kind {
                OptKind::Choice(c) => v.as_str().map_or(false, |s| c.iter().any(|(l, _)| l == s)),
                OptKind::Bool { .. } => v.is_boolean(),
                OptKind::Int { min, max } => v.as_f64().map_or(false, |x| x >= *min as f64 && x <= *max as f64),
                OptKind::Number { min, max } => v.as_f64().map_or(false, |x| x >= *min && x <= *max),
            };
            if !ok {
                return Err(format!("{}: {} is not a valid value", o.name, v));
            }
            let v = match &o.kind {
                OptKind::Int { .. } => json!(v.as_f64().unwrap().round() as i64),
                _ => v.clone(),
            };
            out.insert(o.name.clone(), v);
        }
        Ok(out)
    }

    /// "Model = Pro, Denoise = 1x" (for messages).
    pub fn describe(&self, values: &Map<String, Value>) -> String {
        values.iter().map(|(k, v)| format!("{k} = {}", v.as_str().map(String::from).unwrap_or(v.to_string()))).collect::<Vec<_>>().join(", ")
    }

    /// Placeholder values: {input}, {output}, {command_dir}, {filter_dir}, {Name}, {Name.field}.
    fn placeholders(&self, input: &Path, output: &Path, values: &Map<String, Value>) -> (Vec<(String, String)>, Vec<(String, Vec<String>)>) {
        let mut text = vec![
            ("input".to_string(), input.display().to_string()),
            ("output".to_string(), output.display().to_string()),
            ("command_dir".to_string(), self.command.parent().unwrap_or(Path::new(".")).display().to_string()),
            ("filter_dir".to_string(), self.file.parent().unwrap_or(Path::new(".")).display().to_string()),
        ];
        let mut lists = Vec::new();
        for o in &self.options {
            let v = &values[&o.name];
            match &o.kind {
                OptKind::Choice(c) => {
                    let val = &c.iter().find(|(l, _)| Some(l.as_str()) == v.as_str()).unwrap().1;
                    match val {
                        Value::String(s) => text.push((o.name.clone(), s.clone())),
                        Value::Array(a) => lists.push((o.name.clone(), a.iter().filter_map(|x| x.as_str().map(String::from)).collect())),
                        Value::Object(m) => {
                            for (k, x) in m {
                                let s = x.as_str().map(String::from).unwrap_or(x.to_string());
                                if k == "value" {
                                    text.push((o.name.clone(), s.clone()));
                                }
                                text.push((format!("{}.{k}", o.name), s));
                            }
                        }
                        other => text.push((o.name.clone(), other.to_string())),
                    }
                }
                _ => text.push((o.name.clone(), v.as_str().map(String::from).unwrap_or(v.to_string()))),
            }
        }
        // longest names first, so {Model.file} is filled before {Model}
        text.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        (text, lists)
    }

    /// Fills placeholders, inner ones first: {model.x{scale}} -> {model.x2} -> its value.
    fn fill(s: &str, text: &[(String, String)]) -> String {
        let mut out = s.to_string();
        for _ in 0..4 {
            let before = out.clone();
            for (k, v) in text {
                out = out.replace(&format!("{{{k}}}"), v);
            }
            if out == before {
                break;
            }
        }
        out
    }

    /// The command line for these values.
    pub fn expand_args(&self, input: &Path, output: &Path, values: &Map<String, Value>) -> Vec<String> {
        let (text, lists) = self.placeholders(input, output, values);
        let mut out = Vec::new();
        for a in &self.args {
            if let Some((_, l)) = lists.iter().find(|(k, _)| *a == format!("{{{k}}}")) {
                out.extend(l.iter().map(|x| Self::fill(x, &text)));
            } else {
                out.push(Self::fill(a, &text));
            }
        }
        for o in &self.options {
            if let (OptKind::Bool { args }, Some(true)) = (&o.kind, values[&o.name].as_bool()) {
                out.extend(args.iter().map(|x| Self::fill(x, &text)));
            }
        }
        out
    }

    /// Files this combination needs that are missing (from "requires").
    pub fn missing_files(&self, values: &Map<String, Value>) -> Vec<PathBuf> {
        let (text, _) = self.placeholders(Path::new(""), Path::new(""), values);
        self.requires.iter().map(|r| PathBuf::from(Self::fill(r, &text))).filter(|p| !p.exists()).collect()
    }
}
