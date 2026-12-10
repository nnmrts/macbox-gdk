//! Rigs: which Macs run the game how well. A run records the machine it ran
//! on (`machine` in results.json); `suite share` turns a run into one line
//! and sends it to the Sommelier hub (topic `rigs`); `suite rigs` reads the
//! shared lines back and prints a Markdown table; `suite audit` checks a
//! sample of the lines from Macs like the owner's against the owner's own
//! runs, and tells only the owner.
//!
//! The hub authenticates the sender, so a line is accountable to whoever
//! sent it, and its commit and suite version let anyone run the same build
//! and compare. That makes results spot-checkable, not proven.
//!
//! The line: `rig: CHIP (xP+yE CPU, z GPU) | N GB | macOS V (BUILD) |
//! window WxH | commit SHA [dirty] | suite HASH | fps SPOT V, SPOT V |
//! tests SPOT pf-i, SPOT pp | values SPOT V/V/-/V, SPOT V/V | load others
//! avg A% peak P%, C/T contended | N/M pass`. SHA is the full commit when
//! the line fits in 600 characters (the hub's limit for CHAT), else 12
//! digits. `tests` has one character per test of the spot in spots.toml
//! (fixed by the suite version): `p` pass, `f` fail, `e` error, `i` info,
//! `-` not run; `values` has each of those tests' value at the same place.
//! Fields are told apart by their shape, not their place, so lines with
//! fields missing or added still parse.
//!
//! The line is built from an allow list of fields: machine numbers, commit,
//! suite version, per-test results and load numbers. Nothing else from
//! results.json (paths, notes, errors, the launch environment) reaches it.
//! The hub adds the sender's handle.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::game::game_out;

/// The longest line `share` sends: the hub's limit for a CHAT body.
pub const MAX_LINE: usize = 600;

const MARK: &str = "rig:";

fn output(prog: &str, args: &[&str], dir: Option<&Path>) -> Option<String> {
    let mut c = Command::new(prog);
    c.args(args);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let o = c.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

fn sysctl(key: &str) -> Option<String> {
    output("sysctl", &["-n", key], None).filter(|s| !s.is_empty())
}

fn profiler(kind: &str) -> Value {
    output("system_profiler", &[kind, "-json"], None).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

/// The machine a run is on: chip, cores, RAM, macOS, the main display.
/// Only these fields are taken from system_profiler (never serials or
/// UUIDs). Missing values are left out.
pub fn machine() -> Value {
    let num = |k: &str| sysctl(k).and_then(|v| v.parse::<u64>().ok());
    let mut m = Map::new();
    if let Some(v) = sysctl("machdep.cpu.brand_string") {
        m.insert("chip".into(), json!(v));
    }
    for (key, name) in [("hw.ncpu", "cpu_cores"), ("hw.perflevel0.physicalcpu", "p_cores"), ("hw.perflevel1.physicalcpu", "e_cores")] {
        if let Some(v) = num(key) {
            m.insert(name.into(), json!(v));
        }
    }
    if let Some(b) = num("hw.memsize") {
        m.insert("ram_gb".into(), json!((b as f64 / (1u64 << 30) as f64).round() as u64));
    }
    if let Some(v) = output("sw_vers", &["-productVersion"], None) {
        m.insert("macos".into(), json!(v));
    }
    if let Some(v) = output("sw_vers", &["-buildVersion"], None) {
        m.insert("macos_build".into(), json!(v));
    }
    for (k, v) in from_profiler(&profiler("SPHardwareDataType"), &profiler("SPDisplaysDataType")) {
        // sysctl's values win; system_profiler fills the gaps.
        m.entry(k).or_insert(v);
    }
    Value::Object(m)
}

/// The fields taken from `system_profiler SPHardwareDataType -json` and
/// `SPDisplaysDataType -json`: chip, model, RAM, GPU cores, the main
/// display's resolution.
pub fn from_profiler(hw: &Value, displays: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    let hw = &hw["SPHardwareDataType"][0];
    if let Some(v) = hw["chip_type"].as_str() {
        m.insert("chip".into(), json!(v));
    }
    if let Some(v) = hw["machine_model"].as_str() {
        m.insert("model".into(), json!(v));
    }
    if let Some(gb) = hw["physical_memory"].as_str().and_then(|s| s.strip_suffix(" GB")?.trim().parse::<u64>().ok()) {
        m.insert("ram_gb".into(), json!(gb));
    }
    let gpus = displays["SPDisplaysDataType"].as_array().cloned().unwrap_or_default();
    if let Some(n) = gpus.iter().find_map(|g| g["sppci_cores"].as_str()?.parse::<u64>().ok()) {
        m.insert("gpu_cores".into(), json!(n));
    }
    let screens: Vec<&Value> = gpus.iter().flat_map(|g| g["spdisplays_ndrvs"].as_array().into_iter().flatten()).collect();
    let main = screens.iter().find(|d| d["spdisplays_main"] == "spdisplays_yes").or(screens.first());
    if let Some(d) = main {
        if let Some(v) = d["_spdisplays_resolution"].as_str() {
            m.insert("display".into(), json!(v));
        }
        if let Some(v) = d["_spdisplays_pixels"].as_str() {
            m.insert("display_pixels".into(), json!(v));
        }
    }
    m
}

/// The checked-out commit, and whether the tree has changes.
pub fn commit(root: &Path) -> (Option<String>, bool) {
    let sha = output("git", &["rev-parse", "HEAD"], Some(root)).filter(|s| !s.is_empty());
    let dirty = output("git", &["status", "--porcelain"], Some(root)).is_some_and(|s| !s.is_empty());
    (sha, dirty)
}

/// The suite's version: the first 16 hex digits of spots.toml's SHA-256.
pub fn suite_version(root: &Path) -> Option<String> {
    let path = root.join("tools/macos/game/suite/spots.toml");
    let out = output("shasum", &["-a", "256", &path.to_string_lossy()], None)?;
    out.split_whitespace().next().map(|h| h.chars().take(16).collect())
}

fn fmt_fps(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r:.1}") }
}

/// A test value: at most 4 decimals, no trailing zeros.
fn fmt_val(v: f64) -> String {
    let s = format!("{:.4}", (v * 10000.0).round() / 10000.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

/// The chip with its core counts: `Apple M4 Pro (10P+4E CPU, 20 GPU)`.
fn chip(m: &Value) -> String {
    let name = m["chip"].as_str().unwrap_or("unknown chip");
    let mut parts = Vec::new();
    match (m["p_cores"].as_u64(), m["e_cores"].as_u64(), m["cpu_cores"].as_u64()) {
        (Some(p), Some(e), _) => parts.push(format!("{p}P+{e}E CPU")),
        (_, _, Some(n)) => parts.push(format!("{n} CPU")),
        _ => {}
    }
    if let Some(g) = m["gpu_cores"].as_u64() {
        parts.push(format!("{g} GPU"));
    }
    if parts.is_empty() { name.to_owned() } else { format!("{name} ({})", parts.join(", ")) }
}

/// Field text never holds the separator.
fn clean(s: &str) -> String {
    s.replace(['|', '\n', '\r'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One character per test status: `p` pass, `f` fail, `e` error, `i` info,
/// `-` not run.
fn status_char(s: &Value) -> char {
    match s.as_str() {
        Some("pass") => 'p',
        Some("fail") => 'f',
        Some("error") => 'e',
        Some("info") => 'i',
        _ => '-',
    }
}

/// The spots of a plan (a run's spots.json, or spots.toml's spots as JSON)
/// with all their test ids, enabled or not, in spots.toml's order.
fn plan_tests(plan: &Value) -> Vec<(String, Vec<String>)> {
    let ids = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|t| t["id"].as_str().map(str::to_owned)).collect() };
    plan.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            // spots.json names the list `test`, like spots.toml.
            let tests = if s["test"].is_array() { &s["test"] } else { &s["tests"] };
            Some((s["id"].as_str()?.to_owned(), ids(tests)))
        })
        .collect()
}

/// Per spot, each test's status.
pub type Statuses = Vec<(String, Vec<(String, char)>)>;

/// Per spot, each test's id, status and value.
type Results = Vec<(String, Vec<(String, char, Option<f64>)>)>;

/// A test's status and value (none when it errored or was not run).
fn result_of(t: Option<&Value>) -> (char, Option<f64>) {
    match t {
        Some(t) => {
            let c = status_char(&t["status"]);
            (c, t["value"].as_f64().filter(|_| c != 'e' && c != '-'))
        }
        None => ('-', None),
    }
}

/// A run's per-test statuses and values. With the run's plan (spots.json),
/// each spot lists every test spots.toml has for it, `-` for those not
/// run, so the position of a test is fixed by the suite version. Spots with
/// no test run are left out. Without a plan, only the tests in
/// results.json, in their order.
fn results(r: &Value, plan: Option<&Value>) -> Results {
    let spots = r["spots"].as_array().map(Vec::as_slice).unwrap_or_default();
    let tests_of = |sid: &str| spots.iter().find(|s| s["id"] == sid).and_then(|s| s["tests"].as_array()).map(Vec::as_slice).unwrap_or_default();
    let ran = |row: &[(String, char, Option<f64>)]| row.iter().any(|(_, c, _)| *c != '-');
    let mut out: Results = Vec::new();
    for (sid, ids) in plan.map(plan_tests).unwrap_or_default() {
        let done = tests_of(&sid);
        let row: Vec<(String, char, Option<f64>)> = ids
            .into_iter()
            .map(|id| {
                let (c, v) = result_of(done.iter().find(|t| t["id"] == id.as_str()));
                (id, c, v)
            })
            .collect();
        if ran(&row) {
            out.push((sid, row));
        }
    }
    for s in spots {
        let Some(sid) = s["id"].as_str() else { continue };
        if out.iter().any(|(id, _)| id == sid) {
            continue;
        }
        let row: Vec<(String, char, Option<f64>)> = tests_of(sid)
            .iter()
            .map(|t| {
                let (c, v) = result_of(Some(t));
                (t["id"].as_str().unwrap_or("?").to_owned(), c, v)
            })
            .collect();
        if ran(&row) {
            out.push((sid.to_owned(), row));
        }
    }
    out
}

/// A run's per-test statuses (see `results`).
pub fn statuses(r: &Value, plan: Option<&Value>) -> Statuses {
    results(r, plan).into_iter().map(|(s, row)| (s, row.into_iter().map(|(id, c, _)| (id, c)).collect())).collect()
}

/// The run's load numbers: other processes' CPU (average and peak, percent
/// of one core) and how many tests were contended. None without a load.
fn load_field(r: &Value) -> Option<String> {
    let l = &r["load"];
    let tests = l["tests"].as_u64().filter(|n| *n > 0)?;
    let f = |v: &Value| v.as_f64().map_or("?".into(), fmt_fps);
    let contended = l["contended"].as_array().map_or(0, Vec::len);
    Some(format!("load others avg {}% peak {}%, {contended}/{tests} contended", f(&l["others_avg"]), f(&l["others_peak"])))
}

/// The one-line summary of a run's results.json, with its plan
/// (spots.json) when there is one. Fails when the run has no machine info
/// (it was made before runs recorded it).
pub fn line(r: &Value, plan: Option<&Value>) -> Result<String> {
    let m = &r["machine"];
    if !m.is_object() {
        bail!("this run has no machine info (made before runs recorded it); run the suite again");
    }
    let mut head = vec![format!("{MARK} {}", clean(&chip(m)))];
    if let Some(gb) = m["ram_gb"].as_u64() {
        head.push(format!("{gb} GB"));
    }
    if let Some(v) = m["macos"].as_str() {
        let build = m["macos_build"].as_str().map(|b| format!(" ({})", clean(b))).unwrap_or_default();
        head.push(format!("macOS {}{build}", clean(v)));
    }
    if let Some(w) = m["window"].as_str() {
        head.push(format!("window {}", clean(w)));
    }
    let sha = clean(r["commit"].as_str().unwrap_or("unknown"));
    let dirty = if r["dirty"] == true { " dirty" } else { "" };
    // The commit goes in last: its length depends on the room left.
    let commit_at = head.len();
    if let Some(v) = r["suite_version"].as_str() {
        head.push(format!("suite {}", clean(v)));
    }
    let res = results(r, plan);
    let tests: Vec<String> = res.iter().map(|(s, row)| format!("{} {}", clean(s), row.iter().map(|(_, c, _)| c).collect::<String>())).collect();
    let values: Vec<String> = res
        .iter()
        .map(|(s, row)| format!("{} {}", clean(s), row.iter().map(|(_, _, v)| v.map_or("-".into(), fmt_val)).collect::<Vec<_>>().join("/")))
        .collect();
    let load = load_field(r);
    // Per spot with a sanity test: its fps, `-` when it has none.
    let mut fps = Vec::new();
    let (mut pass, mut total) = (0, 0);
    for s in r["spots"].as_array().into_iter().flatten() {
        let tests = s["tests"].as_array().map(Vec::as_slice).unwrap_or_default();
        if let Some(t) = tests.iter().find(|t| t["kind"] == "sanity") {
            let v = t["value"].as_f64().filter(|_| t["status"] != "error").map_or("-".into(), fmt_fps);
            fps.push(format!("{} {v}", clean(s["id"].as_str().unwrap_or("?"))));
        }
        for t in tests {
            match t["status"].as_str() {
                Some("pass") => {
                    pass += 1;
                    total += 1;
                }
                // `info` only reports a value: neither pass nor fail.
                Some("info") => {}
                _ => total += 1,
            }
        }
    }
    let tail = format!("{pass}/{total} pass");
    let list = |items: &[String], keep: usize| {
        let mut f = items[..keep].join(", ");
        if keep < items.len() {
            f.push_str(&format!(" +{} more", items.len() - keep));
        }
        f.trim_start().to_owned()
    };
    let build = |sha_len: usize, keep_fps: usize, keep_tests: usize, keep_values: usize| {
        let mut parts = head.clone();
        parts.insert(commit_at, format!("commit {}{dirty}", sha.chars().take(sha_len).collect::<String>()));
        for (name, items, keep) in [("fps", &fps, keep_fps), ("tests", &tests, keep_tests), ("values", &values, keep_values)] {
            let f = list(items, keep);
            if !f.is_empty() {
                parts.push(format!("{name} {f}"));
            }
        }
        if let Some(l) = &load {
            parts.push(l.clone());
        }
        parts.push(tail.clone());
        parts.join(" | ")
    };
    let too_long = |s: &str| s.chars().count() > MAX_LINE;
    // The full commit when it fits, else 12 digits; then spots go from the
    // end of the values list, then from the longer of fps and tests, counted
    // as `+N more`.
    let (mut kf, mut kt, mut kv) = (fps.len(), tests.len(), values.len());
    let mut out = build(40, kf, kt, kv);
    if too_long(&out) {
        out = build(12, kf, kt, kv);
    }
    while too_long(&out) && kf + kt + kv > 0 {
        if kv > 0 {
            kv -= 1;
        } else if kf >= kt {
            kf -= 1;
        } else {
            kt -= 1;
        }
        out = build(12, kf, kt, kv);
    }
    Ok(out)
}

/// One shared line, parsed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub chip: String,
    pub ram: Option<String>,
    pub macos: Option<String>,
    pub window: Option<String>,
    pub commit: Option<String>,
    pub dirty: bool,
    pub suite: Option<String>,
    pub fps: Vec<(String, Option<f64>)>,
    /// Per spot, its tests' status characters (see `status_char`).
    pub tests: Vec<(String, String)>,
    /// Spots left out of `tests` for length.
    pub tests_more: usize,
    /// Per spot, its tests' values as sent (`V/V/-`).
    pub values: Vec<(String, String)>,
    /// The load field as sent, without `load `.
    pub load: Option<String>,
    pub pass: Option<(u64, u64)>,
    pub from: Option<String>,
    pub id: Option<u64>,
}

/// A rig line anywhere in `s` (after any prefix, such as a log line's
/// sender and kind). None when there is none or it has no chip.
pub fn parse_line(s: &str) -> Option<Entry> {
    let at = s.find(MARK)?;
    let mut fields = s[at + MARK.len()..].split('|').map(str::trim);
    let chip = fields.next()?.to_owned();
    if chip.is_empty() {
        return None;
    }
    let mut e = Entry { chip, ..Entry::default() };
    for f in fields {
        if let Some(v) = f.strip_prefix("macOS ") {
            e.macos = Some(v.trim().to_owned());
        } else if let Some(v) = f.strip_prefix("window ") {
            e.window = Some(v.trim().to_owned());
        } else if let Some(v) = f.strip_prefix("commit ") {
            let mut words = v.split_whitespace();
            e.commit = words.next().map(str::to_owned);
            e.dirty = words.any(|w| w == "dirty");
        } else if let Some(v) = f.strip_prefix("tests ") {
            for item in v.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                let (item, more) = match item.split_once(" +") {
                    Some((a, b)) => (a.trim(), b),
                    None if item.starts_with('+') => ("", &item[1..]),
                    None => (item, ""),
                };
                if let Some(n) = more.strip_suffix("more").and_then(|n| n.trim().parse().ok()) {
                    e.tests_more = n;
                }
                if let Some((spot, chars)) = item.rsplit_once(char::is_whitespace)
                    && !chars.is_empty()
                    && chars.chars().all(|c| "pfei-".contains(c))
                {
                    e.tests.push((spot.trim().to_owned(), chars.to_owned()));
                }
            }
        } else if let Some(v) = f.strip_prefix("values ") {
            for item in v.split(',').map(str::trim).filter(|i| !i.is_empty() && !i.starts_with('+')) {
                let item = item.split(" +").next().unwrap_or(item);
                if let Some((spot, vals)) = item.rsplit_once(char::is_whitespace) {
                    e.values.push((spot.trim().to_owned(), vals.to_owned()));
                }
            }
        } else if let Some(v) = f.strip_prefix("load ") {
            e.load = Some(v.trim().to_owned());
        } else if let Some(v) = f.strip_prefix("suite ") {
            e.suite = Some(v.trim().to_owned());
        } else if let Some(v) = f.strip_prefix("fps ") {
            for item in v.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                if item.starts_with('+') && item.ends_with("more") {
                    continue;
                }
                // `+N more` can trail the last item.
                let item = item.split(" +").next().unwrap_or(item);
                match item.rsplit_once(char::is_whitespace) {
                    Some((spot, val)) => e.fps.push((spot.trim().to_owned(), val.parse().ok())),
                    None => e.fps.push((item.to_owned(), None)),
                }
            }
        } else if let Some(v) = f.strip_suffix(" pass") {
            if let Some((n, m)) = v.trim().split_once('/')
                && let (Ok(n), Ok(m)) = (n.trim().parse(), m.trim().parse())
            {
                e.pass = Some((n, m));
            }
        } else if f.ends_with(" GB") && f.split_whitespace().next().is_some_and(|n| n.parse::<f64>().is_ok()) {
            e.ram = Some(f.to_owned());
        }
    }
    Some(e)
}

/// The first string under `v` (at any depth) holding a rig line.
fn find_rig(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) if s.contains(MARK) => Some(s),
        Value::Array(a) => a.iter().find_map(find_rig),
        Value::Object(o) => o.values().find_map(find_rig),
        _ => None,
    }
}

fn str_of(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match &v[*k] {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn entry_of_json(v: &Value) -> Option<Entry> {
    let mut e = parse_line(find_rig(v)?)?;
    e.from = str_of(v, &["from", "sender", "author", "name"]);
    e.id = str_of(v, &["id", "seq"]).and_then(|s| s.trim_start_matches('#').parse().ok());
    Some(e)
}

/// Every rig line in `text`: `sommelier log --json` output (one JSON frame
/// per line, or one JSON array), plain log lines, or bare lines. Anything
/// else is skipped.
pub fn parse_input(text: &str) -> Vec<Entry> {
    if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(text.trim()) {
        return a.iter().filter_map(entry_of_json).collect();
    }
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            match serde_json::from_str::<Value>(l) {
                Ok(v @ (Value::Object(_) | Value::Array(_))) => entry_of_json(&v),
                _ => parse_line(l),
            }
        })
        .collect()
}

/// The commit as the table shows and keys it: 12 digits, and `dirty`.
fn short_commit(e: &Entry) -> Option<String> {
    let c: String = e.commit.as_ref()?.chars().take(12).collect();
    Some(if e.dirty { format!("{c} dirty") } else { c })
}

/// The Markdown table: the newest entry per chip, commit, suite version
/// and sender (by message id where there is one, else the later line), so
/// members with the same chip each keep their row; one column per spot's
/// fps.
pub fn table(entries: &[Entry]) -> String {
    let mut order: Vec<(usize, &Entry)> = entries.iter().enumerate().collect();
    // Newest last: by id where both have one, else by position.
    order.sort_by(|a, b| match (a.1.id, b.1.id) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.0.cmp(&b.0),
    });
    let mut newest: BTreeMap<(String, String, String, String), &Entry> = BTreeMap::new();
    for (_, e) in order {
        let key = (e.chip.clone(), short_commit(e).unwrap_or_default(), e.suite.clone().unwrap_or_default(), e.from.clone().unwrap_or_default());
        newest.insert(key, e);
    }
    let mut spots: Vec<String> = Vec::new();
    for e in newest.values() {
        for (s, _) in &e.fps {
            if !spots.contains(s) {
                spots.push(s.clone());
            }
        }
    }
    let with_from = newest.values().any(|e| e.from.is_some());
    let mut head = vec!["Chip".to_owned(), "RAM".into(), "macOS".into(), "Window".into(), "Commit".into(), "Suite".into()];
    head.extend(spots.iter().map(|s| format!("{s} fps")));
    head.push("Pass".into());
    if with_from {
        head.push("From".into());
    }
    let cell = |s: &str| s.replace('|', "\\|");
    let row = |cells: Vec<String>| format!("| {} |\n", cells.iter().map(|c| cell(c)).collect::<Vec<_>>().join(" | "));
    let mut out = row(head.clone());
    out.push_str(&format!("|{}\n", "---|".repeat(head.len())));
    for e in newest.values() {
        let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
        let mut cells = vec![e.chip.clone(), opt(&e.ram), opt(&e.macos), opt(&e.window), opt(&short_commit(e)), opt(&e.suite)];
        for s in &spots {
            let v = e.fps.iter().find(|(id, _)| id == s).and_then(|(_, v)| *v);
            cells.push(v.map_or("-".into(), fmt_fps));
        }
        cells.push(e.pass.map_or("-".into(), |(n, m)| format!("{n}/{m}")));
        if with_from {
            cells.push(opt(&e.from));
        }
        out.push_str(&row(cells));
    }
    out
}

/// The run folders under `base` that have a results.json, oldest first.
pub fn runs(base: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.join("results.json").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// The newest run folder under `base` that has a results.json.
pub fn newest_run(base: &Path) -> Option<PathBuf> {
    runs(base).pop()
}

/// A run folder's results.json, and its spots.json when it has one.
fn read_run(dir: &Path) -> Result<(Value, Option<Value>)> {
    let path = dir.join("results.json");
    let r: Value = serde_json::from_slice(&std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?)
        .with_context(|| format!("parsing {}", path.display()))?;
    let plan = std::fs::read(dir.join("spots.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    Ok((r, plan))
}

/// The Sommelier client: on PATH, else where the hub's docs put it.
fn sommelier_bin() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join("sommelier"))
        .find(|p| p.is_file());
    on_path.or_else(|| {
        let p = PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/sommelier/bin/sommelier");
        p.is_file().then_some(p)
    })
}

const SETUP: &str = "To send it: put the `sommelier` client on PATH, and set SOMMELIER_URL (the hub, e.g. wss://HOST) and SOMMELIER_TOKEN_FILE (a file holding your member token; ask the hub's owner for one). See docs/suite.md, \"Sharing needs a member token\".";

/// What a member who joined with a key needs, for the hub's refusal.
const NEEDS_TOKEN: &str = "The hub refused the line: a member who joined with a key starts at tier 0, and tier 0 may not send chat messages, on topic rigs neither. To share, ask the hub's owner privately for a member token, save it in a file only you can read, set SOMMELIER_TOKEN_FILE to that file, check with `sommelier whoami`, and run `cargo xtask suite share` again. Details: docs/suite.md, \"Sharing needs a member token\".";

/// Whether the hub's answer is a refusal for the sender's tier.
pub fn tier_refused(stderr: &str) -> bool {
    stderr.contains("tier 0 may not") || stderr.contains("no tier:")
}

/// `suite share`: the line for a run (default: the newest), sent to the hub
/// with topic `rigs`, or only printed with `dry_run`. A run without a
/// commit is refused, and so is one from a tree with changes unless
/// `allow_dirty` (its line then says `dirty`).
pub fn share(run: Option<PathBuf>, dry_run: bool, allow_dirty: bool) -> Result<()> {
    let dir = match run {
        Some(d) => d,
        None => {
            let base = game_out().join("suite");
            newest_run(&base).with_context(|| format!("no run with a results.json in {}", base.display()))?
        }
    };
    let (r, plan) = read_run(&dir)?;
    if r["state"] != "done" {
        eprintln!("note: run {} is {}, not done", dir.display(), r["state"].as_str().unwrap_or("unknown"));
    }
    if !r["commit"].is_string() {
        bail!("run {} has no commit recorded, so nobody could check it; run the suite again", dir.display());
    }
    if r["dirty"] == true && !allow_dirty {
        bail!(
            "run {} was made from a tree with uncommitted changes, so its commit does not say what ran. Commit and run again, or pass --allow-dirty (the line then says dirty)",
            dir.display()
        );
    }
    let l = line(&r, plan.as_ref())?;
    if dry_run {
        println!("{l}");
        return Ok(());
    }
    let bin = sommelier_bin();
    let token = std::env::var_os("SOMMELIER_TOKEN_FILE").is_some() || std::env::var_os("SOMMELIER_TOKEN").is_some();
    let url = std::env::var_os("SOMMELIER_URL").is_some();
    let (Some(bin), true, true) = (bin.as_ref(), token, url) else {
        println!("{l}");
        let mut missing = Vec::new();
        if bin.is_none() {
            missing.push("the sommelier client");
        }
        if !url {
            missing.push("SOMMELIER_URL");
        }
        if !token {
            missing.push("SOMMELIER_TOKEN_FILE");
        }
        bail!("not sent: missing {}. {SETUP}", missing.join(", "));
    };
    let o = Command::new(bin).args(["send", "CHAT", &l, "--topic", "rigs"]).output().with_context(|| format!("running {}", bin.display()))?;
    if !o.status.success() {
        println!("{l}");
        let err = String::from_utf8_lossy(&o.stderr);
        if tier_refused(&err) {
            bail!("{NEEDS_TOKEN}\n(hub: {})", err.trim());
        }
        bail!("sommelier send failed: {}", err.trim());
    }
    println!("{l}");
    println!("sent {}", String::from_utf8_lossy(&o.stdout).trim());
    Ok(())
}

/// The shared lines from a file (`-`: stdin) or from the hub's log.
fn read_entries(from: Option<PathBuf>) -> Result<Vec<Entry>> {
    let text = match from {
        Some(p) if p.as_os_str() == "-" => std::io::read_to_string(std::io::stdin())?,
        Some(p) => std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?,
        None => {
            let Some(bin) = sommelier_bin() else {
                bail!("no sommelier client found; use --from FILE. {SETUP}");
            };
            let o = Command::new(&bin)
                .args(["log", "--topic", "rigs", "--json", "--limit", "1000"])
                .output()
                .with_context(|| format!("running {}", bin.display()))?;
            if !o.status.success() {
                bail!("sommelier log failed: {}. {SETUP}", String::from_utf8_lossy(&o.stderr).trim());
            }
            String::from_utf8_lossy(&o.stdout).into_owned()
        }
    };
    let entries = parse_input(&text);
    if entries.is_empty() {
        bail!("no rig lines found");
    }
    Ok(entries)
}

/// `suite rigs`: the table from a file (`-`: stdin) or from the hub's log.
pub fn rigs(from: Option<PathBuf>) -> Result<()> {
    print!("{}", table(&read_entries(from)?));
    Ok(())
}

/// SplitMix64: a small seeded generator, so a sample can be drawn again.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// `n` distinct indices below `len`, the same for the same seed, in
/// ascending order. All of them when `n >= len`.
pub fn sample(len: usize, n: usize, seed: u64) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..len).collect();
    let mut rng = SplitMix(seed);
    let n = n.min(len);
    // A partial Fisher-Yates shuffle.
    for i in 0..n {
        let j = i + (rng.next() % (len - i) as u64) as usize;
        idx.swap(i, j);
    }
    let mut out = idx[..n].to_vec();
    out.sort_unstable();
    out
}

/// What an audit found for one line.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Every test both sides ran agrees on pass or fail.
    Reproduced { runs: usize, tests: usize },
    /// These tests (`spot:test`) came out the other way in every local run.
    NotReproduced(Vec<String>),
    /// No local run to compare with (or none sharing a test).
    NoLocal,
}

/// Pass or fail; None for `info` and tests not run.
fn passed(c: char) -> Option<bool> {
    match c {
        'p' => Some(true),
        'f' | 'e' => Some(false),
        _ => None,
    }
}

/// A line's per-test results against the owner's own runs at the same
/// commit and suite version. Test positions are read from each local run's
/// plan (same suite version: same tests per spot). A test is not
/// reproduced when it passed in the line and failed in every local run that ran it, or the
/// other way round, so a test that is flaky locally is not held against
/// the line.
pub fn compare(line: &[(String, String)], locals: &[Statuses]) -> Verdict {
    let mut unmatched = Vec::new();
    let mut compared = 0;
    for (spot, chars) in line {
        let n = chars.chars().count();
        let all: Vec<&Vec<(String, char)>> = locals.iter().filter_map(|l| l.iter().find(|(s, _)| s == spot).map(|(_, r)| r)).collect();
        let rows: Vec<&&Vec<(String, char)>> = all.iter().filter(|r| r.len() == n).collect();
        match (all.first(), rows.first()) {
            (None, _) => continue,
            (Some(a), None) => {
                unmatched.push(format!("{spot} ({n} tests in the line, {} here)", a.len()));
                continue;
            }
            _ => {}
        }
        for (i, c) in chars.chars().enumerate() {
            let Some(theirs) = passed(c) else { continue };
            let ours: Vec<bool> = rows.iter().filter_map(|r| passed(r[i].1)).collect();
            if ours.is_empty() {
                continue;
            }
            compared += 1;
            if !ours.contains(&theirs) {
                let word = |p: bool| if p { "pass" } else { "fail" };
                unmatched.push(format!("{spot}:{} (line {}, here {})", rows[0][i].0, word(theirs), word(!theirs)));
            }
        }
    }
    if !unmatched.is_empty() {
        Verdict::NotReproduced(unmatched)
    } else if compared == 0 {
        Verdict::NoLocal
    } else {
        Verdict::Reproduced { runs: locals.len(), tests: compared }
    }
}

/// Whether a local run is one to audit `e` against: same commit (the line
/// may hold a prefix), same suite version, and a clean tree.
fn same_build(r: &Value, e: &Entry) -> bool {
    let (Some(c), Some(s)) = (e.commit.as_deref(), e.suite.as_deref()) else { return false };
    c.len() >= 7
        && r["commit"].as_str().is_some_and(|rc| rc.starts_with(c))
        && r["suite_version"].as_str().is_some_and(|rs| rs.starts_with(s) || s.starts_with(rs))
        && r["dirty"] != true
}

/// The command that makes a local run to audit `e` against. With the
/// commit's spots.toml (`plan`), it runs exactly the line's tests;
/// without, the line's spots.
pub fn audit_command(e: &Entry, plan: Option<&Value>) -> String {
    let commit = e.commit.as_deref().unwrap_or("COMMIT");
    let spots: Vec<&str> = e.tests.iter().map(|(s, _)| s.as_str()).collect();
    let mut cmd = format!("git switch --detach {commit} && cargo xtask suite run --launch");
    if !spots.is_empty() {
        cmd.push_str(&format!(" --spots {}", spots.join(",")));
    }
    let known = plan.map(plan_tests).unwrap_or_default();
    let mut tests = Vec::new();
    for (spot, chars) in &e.tests {
        let Some((_, ids)) = known.iter().find(|(s, _)| s == spot).filter(|(_, ids)| ids.len() == chars.chars().count()) else {
            return cmd;
        };
        tests.extend(chars.chars().zip(ids).filter(|(c, _)| *c != '-').map(|(_, id)| format!("{spot}:{id}")));
    }
    if !tests.is_empty() {
        cmd.push_str(&format!(" --tests {}", tests.join(",")));
    }
    cmd
}

/// spots.toml's spots at `commit`, as JSON shaped like a run's spots.json.
fn plan_at(root: &Path, commit: &str) -> Option<Value> {
    let text = output("git", &["show", &format!("{commit}:tools/macos/game/suite/spots.toml")], Some(root))?;
    let cfg: super::config::Config = toml::from_str(&text).ok()?;
    serde_json::to_value(cfg.spots).ok()
}

/// A chip's family: its generation (`M5` of `Apple M5 Pro (12P+6E CPU)`),
/// which sets the GPU family. None when the name has none.
pub fn chip_family(chip: &str) -> Option<String> {
    chip.split(|c: char| !c.is_ascii_alphanumeric())
        .find(|w| w.len() >= 2 && w.starts_with('M') && w[1..].chars().all(|c| c.is_ascii_digit()))
        .map(str::to_owned)
}

/// The major version of a macOS version: 27 of `27.3 (27D60)`.
pub fn macos_major(v: &str) -> Option<u32> {
    v.trim().split(['.', ' ']).next()?.parse().ok()
}

/// Whether a line comes from a Mac comparable with this one (`family`,
/// `major`): the same chip family and macOS major version. Pass or fail
/// differ with the GPU family and the OS, so only those lines are audited.
pub fn comparable(e: &Entry, family: Option<&str>, major: Option<u32>) -> bool {
    let (Some(f), Some(m)) = (family, major) else { return false };
    chip_family(&e.chip).as_deref() == Some(f) && e.macos.as_deref().and_then(macos_major) == Some(m)
}

/// The sample's seed from a public commit: its first 16 hex digits.
pub fn seed_of(sha: &str) -> Option<u64> {
    u64::from_str_radix(sha.get(..16)?, 16).ok()
}

/// `suite audit`: checks `n` shared lines from Macs like this one (same
/// chip family and macOS major) against the owner's own runs at the same
/// commit and suite version. The sample is drawn with a seed anyone can
/// check: the commit `seed_ref` names (default origin/main). The result is
/// printed here only; nothing is sent.
pub fn audit(root: &Path, from: Option<PathBuf>, n: usize, seed_ref: &str) -> Result<()> {
    let mut entries = read_entries(from)?;
    // A fixed order: by message id where every line has one, else as read.
    if entries.iter().all(|e| e.id.is_some()) {
        entries.sort_by_key(|e| e.id);
    }
    let sha = output("git", &["rev-parse", "--verify", "--quiet", &format!("{seed_ref}^{{commit}}")], Some(root))
        .with_context(|| format!("{seed_ref} names no commit here; fetch it, or pass --seed-commit"))?;
    let seed = seed_of(&sha).with_context(|| format!("{sha} is not a commit sha"))?;
    let family = sysctl("machdep.cpu.brand_string").as_deref().and_then(chip_family);
    let major = output("sw_vers", &["-productVersion"], None).as_deref().and_then(macos_major);
    let here = format!("{} on macOS {}", family.as_deref().unwrap_or("unknown chip"), major.map_or("?".into(), |m| m.to_string()));
    let (same, other): (Vec<&Entry>, Vec<&Entry>) = entries.iter().partition(|e| comparable(e, family.as_deref(), major));
    let base = game_out().join("suite");
    let local: Vec<(PathBuf, Value, Option<Value>)> =
        runs(&base).into_iter().filter_map(|d| read_run(&d).ok().map(|(r, p)| (d, r, p))).collect();
    let picked = sample(same.len(), n, seed);
    println!(
        "auditing {} of {} lines from Macs like this one ({here}) against {} local runs; seed from commit {sha} ({seed_ref})",
        picked.len(),
        same.len(),
        local.len()
    );
    if !other.is_empty() {
        println!("{} lines not comparable here (another chip family or macOS major version), not checked", other.len());
    }
    let mut unmatched = 0;
    for (k, i) in picked.into_iter().enumerate() {
        let e = same[i];
        let who = match (&e.id, &e.from) {
            (Some(id), Some(f)) => format!("#{id} {f}"),
            (Some(id), None) => format!("#{id}"),
            (None, Some(f)) => f.clone(),
            (None, None) => format!("sampled line {}", k + 1),
        };
        let what = format!(
            "{who}: {} at {}{} suite {}",
            e.chip,
            e.commit.as_deref().unwrap_or("?"),
            if e.dirty { " (dirty)" } else { "" },
            e.suite.as_deref().unwrap_or("?")
        );
        if e.commit.as_ref().is_none_or(|c| c.len() < 7) || e.suite.is_none() || e.tests.is_empty() {
            println!("{what}: cannot audit: the line has no commit, suite version or per-test results");
            continue;
        }
        let commit = e.commit.as_deref().unwrap_or_default();
        // A local run without its spots.json reads positions from the
        // commit's spots.toml.
        let at_commit = plan_at(root, commit);
        let mine: Vec<Statuses> =
            local.iter().filter(|(_, r, _)| same_build(r, e)).map(|(_, r, p)| statuses(r, p.as_ref().or(at_commit.as_ref()))).collect();
        match compare(&e.tests, &mine) {
            Verdict::Reproduced { runs, tests } => println!("{what}: reproduced here ({tests} tests, {runs} local runs)"),
            Verdict::NotReproduced(t) => {
                unmatched += 1;
                println!("{what}: not reproduced here: {}", t.join(", "));
            }
            Verdict::NoLocal => {
                let cmd = audit_command(e, at_commit.as_ref());
                let with = if mine.is_empty() { "" } else { " with these tests" };
                println!("{what}: no local run at {commit}{with}: run `{cmd}`");
            }
        }
    }
    println!("This result is for you only: nothing was sent to the hub.");
    if unmatched > 0 {
        println!(
            "{unmatched} line(s) not reproduced here. That most often comes from a setup difference (display, settings, a test that is flaky on that Mac), so ask the member privately and look at it together."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Value {
        json!({
            "state": "done",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "dirty": true,
            "suite_version": "0123456789abcdef",
            "machine": {
                "chip": "Apple M9 Test", "cpu_cores": 12, "p_cores": 8, "e_cores": 4, "gpu_cores": 30,
                "ram_gb": 36, "macos": "99.1", "macos_build": "99A123", "window": "1280x720",
            },
            "spots": [
                {"id": "alpha", "tests": [
                    {"id": "sanity", "kind": "sanity", "status": "pass", "value": 31.25},
                    {"id": "flick", "kind": "flicker", "status": "fail", "value": 4.0},
                ]},
                {"id": "beta", "tests": [
                    {"id": "sanity", "kind": "sanity", "status": "error", "value": null},
                    {"id": "misses", "kind": "misses", "status": "info", "value": 3},
                ]},
                {"id": "gamma", "tests": [
                    {"id": "sanity", "kind": "sanity", "status": "fail", "value": 12.0},
                ]},
                {"id": "delta", "tests": [{"id": "bar", "kind": "vertical_bar", "status": "pass", "value": 0}]},
            ],
        })
    }

    #[test]
    fn builds_the_line() {
        let l = line(&run(), None).unwrap();
        assert_eq!(
            l,
            "rig: Apple M9 Test (8P+4E CPU, 30 GPU) | 36 GB | macOS 99.1 (99A123) | window 1280x720 | commit 0123456789abcdef0123456789abcdef01234567 dirty | suite 0123456789abcdef | fps alpha 31.3, beta -, gamma 12 | tests alpha pf, beta ei, gamma f, delta p | values alpha 31.25/4, beta -/3, gamma 12, delta 0 | 2/5 pass"
        );
        assert!(l.len() <= MAX_LINE);
    }

    /// Only allowed fields reach the shared line: no path, user name,
    /// process name, note, error or launch environment, also from runs
    /// written before load kept numbers only.
    #[test]
    fn shared_line_holds_no_paths_or_process_names() {
        let mut r = run();
        r["run_dir"] = json!("/Users/someone/Library/Caches/macbox-gdk/game/runs/1");
        r["env"] = json!("WINEPREFIX=/Users/someone/pfx MACBOX_X=1");
        r["error"] = json!("could not read /Users/someone/secret.txt");
        r["machine"]["model"] = json!("Mac99,1");
        r["machine"]["display"] = json!("Studio Display 5K");
        let old_load = json!({
            "before": {"cpu_others": 10.0, "top": [["Private Chat App", 50.0]]},
            "during": {"avg": {"cpu_others": 30.0, "top": [["Private Chat App", 30.0], ["Other Game", 9.0]]}, "peak": {"cpu_others": 70.0}},
            "contended": false,
        });
        for s in r["spots"].as_array_mut().unwrap() {
            for t in s["tests"].as_array_mut().unwrap() {
                t["note"] = json!("frame at /Users/someone/x.png, Private Chat App busy");
                t["frames"] = json!(["alpha/sanity/frame.png"]);
                t["load"] = old_load.clone();
            }
        }
        r["load"] = json!({"tests": 6, "contended": ["alpha:flick"], "others_avg": 30.04, "others_peak": 70.0, "top": ["Private Chat App"]});
        let l = line(&r, Some(&plan())).unwrap();
        for bad in ["Users", "someone", "secret", "Private", "Chat", "Other Game", "WINEPREFIX", "Mac99", "Studio", ".png", "~"] {
            assert!(!l.contains(bad), "{bad} in {l}");
        }
        assert!(l.contains(" | load others avg 30% peak 70%, 1/6 contended | "), "{l}");
        // Every field is one of the allowed ones.
        let fields: Vec<&str> = l.split(" | ").collect();
        assert!(fields[0].starts_with("rig: Apple M9 Test"));
        for f in &fields[1..] {
            let word = f.split_whitespace().next().unwrap_or("");
            let known = ["macOS", "window", "commit", "suite", "fps", "tests", "values", "load"].contains(&word)
                || f.ends_with(" GB")
                || f.ends_with(" pass");
            assert!(known, "unexpected field {f:?} in {l}");
        }
    }

    /// The plan has every test of each chosen spot, enabled or not.
    fn plan() -> Value {
        json!([
            {"id": "alpha", "test": [{"id": "sanity"}, {"id": "off"}, {"id": "flick"}]},
            {"id": "beta", "test": [{"id": "sanity"}, {"id": "misses"}]},
            {"id": "gamma", "test": [{"id": "sanity"}]},
            {"id": "delta", "test": [{"id": "bar"}, {"id": "later"}]},
            {"id": "unrun", "test": [{"id": "sanity"}]},
        ])
    }

    #[test]
    fn plan_fixes_test_positions() {
        let st = statuses(&run(), Some(&plan()));
        let row = |s: &str| st.iter().find(|(id, _)| id == s).map(|(_, r)| r.iter().map(|(_, c)| c).collect::<String>());
        assert_eq!(row("alpha").as_deref(), Some("p-f"));
        assert_eq!(row("beta").as_deref(), Some("ei"));
        assert_eq!(row("delta").as_deref(), Some("p-"));
        assert_eq!(row("unrun"), None);
        assert_eq!(st[0].1[2], ("flick".to_owned(), 'f'));
        let l = line(&run(), Some(&plan())).unwrap();
        assert!(l.contains(" | tests alpha p-f, beta ei, gamma f, delta p- | values alpha 31.25/-/4, beta -/3, gamma 12, delta 0/- | "), "{l}");
    }

    #[test]
    fn short_commit_when_the_full_one_does_not_fit() {
        let mut r = run();
        // Padded to just over the limit with the full commit.
        let spots: Vec<Value> = (0..4)
            .map(|i| json!({"id": format!("spot-{i:02}"), "tests": [{"id": "sanity", "kind": "sanity", "status": "pass", "value": 30.0}]}))
            .collect();
        r["spots"] = json!(spots);
        let full = line(&r, None).unwrap();
        assert!(full.contains("commit 0123456789abcdef0123456789abcdef01234567 dirty"), "{full}");
        r["machine"]["chip"] = json!(format!("Apple M9 Test {}", "x".repeat(MAX_LINE - full.chars().count() + 5)));
        let short = line(&r, None).unwrap();
        assert!(short.chars().count() <= MAX_LINE);
        assert!(short.contains("commit 0123456789ab dirty |"), "{short}");
        assert!(!short.contains(" more"), "{short}");
    }

    #[test]
    fn line_needs_machine_info() {
        let mut r = run();
        r.as_object_mut().unwrap().remove("machine");
        assert!(line(&r, None).is_err());
    }

    #[test]
    fn long_lines_drop_spots() {
        let mut r = run();
        let spots: Vec<Value> = (0..60)
            .map(|i| json!({"id": format!("spot-number-{i}"), "tests": [{"kind": "sanity", "status": "pass", "value": 30.0}]}))
            .collect();
        r["spots"] = json!(spots);
        let l = line(&r, None).unwrap();
        assert!(l.chars().count() <= MAX_LINE, "{} chars", l.len());
        assert!(l.contains(" more | 60/60 pass"), "{l}");
        assert!(l.contains("commit 0123456789ab dirty |"), "{l}");
        let e = parse_line(&l).unwrap();
        assert!(!e.fps.is_empty() && e.fps.len() < 60);
        assert!(e.fps.iter().all(|(s, v)| s.starts_with("spot-number-") && *v == Some(30.0)), "{:?}", e.fps);
        assert!(!e.tests.is_empty() && e.tests.len() < 60);
        assert_eq!(e.tests.len() + e.tests_more, 60);
        assert!(e.tests.iter().all(|(s, c)| s.starts_with("spot-number-") && c == "p"), "{:?}", e.tests);
        assert_eq!(e.pass, Some((60, 60)));
    }

    #[test]
    fn line_round_trips() {
        let e = parse_line(&line(&run(), None).unwrap()).unwrap();
        assert_eq!(e.chip, "Apple M9 Test (8P+4E CPU, 30 GPU)");
        assert_eq!(e.ram.as_deref(), Some("36 GB"));
        assert_eq!(e.macos.as_deref(), Some("99.1 (99A123)"));
        assert_eq!(e.window.as_deref(), Some("1280x720"));
        assert_eq!(e.commit.as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));
        assert!(e.dirty);
        assert_eq!(e.suite.as_deref(), Some("0123456789abcdef"));
        assert_eq!(e.fps, vec![("alpha".into(), Some(31.3)), ("beta".into(), None), ("gamma".into(), Some(12.0))]);
        let t = |s: &str, c: &str| (s.to_owned(), c.to_owned());
        assert_eq!(e.tests, vec![t("alpha", "pf"), t("beta", "ei"), t("gamma", "f"), t("delta", "p")]);
        assert_eq!(e.tests_more, 0);
        assert_eq!(e.values, vec![t("alpha", "31.25/4"), t("beta", "-/3"), t("gamma", "12"), t("delta", "0")]);
        assert_eq!(e.pass, Some((2, 5)));
    }

    #[test]
    fn parser_is_tolerant() {
        // A log line's prefix, fields missing, reordered and unknown.
        let e = parse_line("#41 someone CHAT rigs: rig: Apple M7 | 3/4 pass | extra stuff | 16 GB | fps a 20, b x").unwrap();
        assert_eq!(e.chip, "Apple M7");
        assert_eq!(e.ram.as_deref(), Some("16 GB"));
        assert_eq!(e.pass, Some((3, 4)));
        assert_eq!(e.fps, vec![("a".into(), Some(20.0)), ("b".into(), None)]);
        assert_eq!(e.commit, None);
        assert!(e.tests.is_empty());
        // An older line's short commit; a cut tests list; a garbled entry.
        let e = parse_line("rig: Apple M7 | commit abcdef1 dirty | tests a pf, b x?z, c p- +2 more").unwrap();
        assert_eq!((e.commit.as_deref(), e.dirty), (Some("abcdef1"), true));
        assert_eq!(e.tests, vec![("a".into(), "pf".into()), ("c".into(), "p-".into())]);
        assert_eq!(e.tests_more, 2);
        assert_eq!(parse_line("rig: Apple M7 | tests +3 more").unwrap().tests_more, 3);
        assert!(parse_line("hello there").is_none());
        assert!(parse_line("rig:  | 1/2 pass").is_none());
    }

    #[test]
    fn reads_json_frames_and_plain_lines() {
        let text = [
            r#"{"id": 7, "from": "tester-a", "kind": "CHAT", "topic": "rigs", "body": "rig: Apple M7 | 16 GB | commit aaaaaaa | fps a 20 | 1/1 pass"}"#,
            r#"{"id": 9, "msg": {"from": "x", "text": "rig: Apple M7 | 16 GB | commit aaaaaaa | fps a 25 | 1/1 pass"}, "from": "tester-b"}"#,
            "not json and no rig",
            r#"{"id": 8, "body": "something else"}"#,
            "rig: Apple M8 | 24 GB | commit bbbbbbb | fps a 40, b 35 | 2/2 pass",
        ]
        .join("\n");
        let es = parse_input(&text);
        assert_eq!(es.len(), 3);
        assert_eq!(es[0].from.as_deref(), Some("tester-a"));
        assert_eq!(es[0].id, Some(7));
        assert_eq!(es[1].fps, vec![("a".into(), Some(25.0))]);
        let arr = format!("[{}]", r#"{"id": 1, "body": "rig: Apple M7 | 1/1 pass"}"#);
        assert_eq!(parse_input(&arr).len(), 1);
    }

    #[test]
    fn table_keeps_the_newest_per_sender_chip_and_commit() {
        let es = parse_input(
            &[
                r#"{"id": 5, "from": "b", "body": "rig: Apple M7 | 16 GB | commit aaaaaaaaaaaa | suite 1111 | fps a 21 | 0/1 pass"}"#,
                r#"{"id": 9, "from": "b", "body": "rig: Apple M7 | 16 GB | commit aaaaaaaaaaaaaaaa | suite 1111 | fps a 25 | 1/1 pass"}"#,
                r#"{"id": 7, "from": "a", "body": "rig: Apple M7 | 16 GB | commit aaaaaaaaaaaa | suite 1111 | fps a 20 | 0/1 pass"}"#,
                r#"{"id": 8, "from": "d", "body": "rig: Apple M7 | 16 GB | commit aaaaaaaaaaaa | suite 2222 | fps a 22 | 1/1 pass"}"#,
                r#"{"id": 6, "from": "e", "body": "rig: Apple M7 | 16 GB | commit aaaaaaaaaaaa dirty | suite 1111 | fps a 99 | 1/1 pass"}"#,
                r#"{"id": 10, "from": "c", "body": "rig: Apple M8 | 24 GB | commit bbbbbbb | suite 1111 | fps a 40, b 35.5 | 2/2 pass"}"#,
            ]
            .join("\n"),
        );
        let t = table(&es);
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "| Chip | RAM | macOS | Window | Commit | Suite | a fps | b fps | Pass | From |");
        assert_eq!(lines[1], "|---|---|---|---|---|---|---|---|---|---|");
        // a and b share chip, commit and suite: both keep a row; b's older
        // line (id 5) gives way to its newer one.
        assert_eq!(lines[2], "| Apple M7 | 16 GB | - | - | aaaaaaaaaaaa | 1111 | 20 | - | 0/1 | a |");
        assert_eq!(lines[3], "| Apple M7 | 16 GB | - | - | aaaaaaaaaaaa | 1111 | 25 | - | 1/1 | b |");
        assert_eq!(lines[4], "| Apple M7 | 16 GB | - | - | aaaaaaaaaaaa | 2222 | 22 | - | 1/1 | d |");
        assert_eq!(lines[5], "| Apple M7 | 16 GB | - | - | aaaaaaaaaaaa dirty | 1111 | 99 | - | 1/1 | e |");
        assert_eq!(lines[6], "| Apple M8 | 24 GB | - | - | bbbbbbb | 1111 | 40 | 35.5 | 2/2 | c |");
        assert_eq!(lines.len(), 7);
    }

    #[test]
    fn reads_system_profiler_fields() {
        let hw = json!({"SPHardwareDataType": [{
            "chip_type": "Apple M9 Test", "machine_model": "Mac99,1", "physical_memory": "36 GB",
            "serial_number": "NOTKEPT",
        }]});
        let disp = json!({"SPDisplaysDataType": [{
            "sppci_cores": "30",
            "spdisplays_ndrvs": [
                {"_spdisplays_resolution": "1920 x 1080 @ 60.00Hz", "_spdisplays_pixels": "1920 x 1080"},
                {"_spdisplays_resolution": "1512 x 982 @ 120.00Hz", "_spdisplays_pixels": "3024 x 1964", "spdisplays_main": "spdisplays_yes"},
            ],
        }]});
        let m = Value::Object(from_profiler(&hw, &disp));
        assert_eq!(m["chip"], "Apple M9 Test");
        assert_eq!(m["model"], "Mac99,1");
        assert_eq!(m["ram_gb"], 36);
        assert_eq!(m["gpu_cores"], 30);
        assert_eq!(m["display"], "1512 x 982 @ 120.00Hz");
        assert_eq!(m["display_pixels"], "3024 x 1964");
        assert!(!m.to_string().contains("NOTKEPT"));
    }

    #[test]
    fn newest_run_skips_folders_without_results() {
        let d = tempfile::tempdir().unwrap();
        for (name, results) in [("20260101-000000", true), ("20260102-000000", true), ("20260103-000000", false), ("baseline", false)] {
            std::fs::create_dir_all(d.path().join(name)).unwrap();
            if results {
                std::fs::write(d.path().join(name).join("results.json"), "{}").unwrap();
            }
        }
        assert_eq!(newest_run(d.path()), Some(d.path().join("20260102-000000")));
    }

    #[test]
    fn sampling_is_seeded() {
        let a = sample(50, 5, 42);
        assert_eq!(a, sample(50, 5, 42));
        assert_eq!(a.len(), 5);
        assert!(a.windows(2).all(|w| w[0] < w[1]) && a.iter().all(|&i| i < 50));
        assert_ne!(a, sample(50, 5, 43));
        assert_eq!(sample(3, 10, 1), vec![0, 1, 2]);
        assert!(sample(0, 3, 1).is_empty());
    }

    fn st(rows: &[(&str, &[(&str, char)])]) -> Statuses {
        rows.iter().map(|(s, r)| (s.to_string(), r.iter().map(|(t, c)| (t.to_string(), *c)).collect())).collect()
    }

    fn tl(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter().map(|(s, c)| (s.to_string(), c.to_string())).collect()
    }

    #[test]
    fn compares_pass_and_fail_per_test() {
        let local = st(&[("alpha", &[("sanity", 'p'), ("off", '-'), ("flick", 'f')]), ("beta", &[("sanity", 'e'), ("misses", 'i')])]);
        // Same results; error counts as fail; info and not-run are skipped.
        assert_eq!(compare(&tl(&[("alpha", "pff"), ("beta", "fp")]), std::slice::from_ref(&local)), Verdict::Reproduced { runs: 1, tests: 3 });
        // A flipped test is named.
        assert_eq!(
            compare(&tl(&[("alpha", "p-p"), ("beta", "pi")]), std::slice::from_ref(&local)),
            Verdict::NotReproduced(vec!["alpha:flick (line pass, here fail)".into(), "beta:sanity (line pass, here fail)".into()])
        );
        // A test flaky locally is not held against the line.
        let other = st(&[("alpha", &[("sanity", 'p'), ("off", '-'), ("flick", 'p')])]);
        assert_eq!(compare(&tl(&[("alpha", "p-p")]), &[local.clone(), other]), Verdict::Reproduced { runs: 2, tests: 2 });
        // A spot with another number of tests is not reproduced.
        assert!(matches!(compare(&tl(&[("alpha", "pf")]), std::slice::from_ref(&local)), Verdict::NotReproduced(d) if d[0].starts_with("alpha (2 tests")));
        // Nothing in common, or no local run.
        assert_eq!(compare(&tl(&[("gamma", "p")]), &[local]), Verdict::NoLocal);
        assert_eq!(compare(&tl(&[("alpha", "pff")]), &[]), Verdict::NoLocal);
    }

    #[test]
    fn audits_only_against_the_same_clean_build() {
        let e = parse_line("rig: Apple M7 | commit 0123456789ab | suite 0123456789abcdef | tests alpha p | 1/1 pass").unwrap();
        let mut r = run();
        r["dirty"] = json!(false);
        assert!(same_build(&r, &e));
        r["suite_version"] = json!("fedcba9876543210");
        assert!(!same_build(&r, &e));
        let mut r = run();
        assert!(!same_build(&r, &e), "a dirty local run is no reference");
        r["dirty"] = json!(false);
        r["commit"] = json!("1123456789abcdef0123456789abcdef01234567");
        assert!(!same_build(&r, &e));
    }

    #[test]
    fn audits_only_macs_like_this_one() {
        assert_eq!(chip_family("Apple M5 Pro (12P+6E CPU, 20 GPU)").as_deref(), Some("M5"));
        assert_eq!(chip_family("Apple M1").as_deref(), Some("M1"));
        assert_eq!(chip_family("Intel(R) Core(TM) i9"), None);
        assert_eq!(macos_major("27.3 (27D60)"), Some(27));
        assert_eq!(macos_major("15"), Some(15));
        let e = |l: &str| parse_line(l).unwrap();
        let m5 = e("rig: Apple M5 Max (12P+4E CPU, 40 GPU) | macOS 27.1 (27B5) | 1/1 pass");
        assert!(comparable(&m5, Some("M5"), Some(27)));
        assert!(!comparable(&m5, Some("M4"), Some(27)), "another chip family");
        assert!(!comparable(&m5, Some("M5"), Some(26)), "another macOS major");
        assert!(!comparable(&e("rig: Apple M5 | 1/1 pass"), Some("M5"), Some(27)), "no macOS in the line");
        assert!(!comparable(&m5, None, Some(27)), "this Mac unknown");
    }

    #[test]
    fn knows_the_hubs_tier_refusal() {
        assert!(tier_refused("sommelier: error: tier 0 may not use the message kind CHAT: a new key may only use whoami, ..."));
        assert!(tier_refused("sommelier: error: no tier: this key has no standing (revoked, ...), it may not use the message kind CHAT"));
        assert!(!tier_refused("sommelier: error: rate limit: slow down"));
    }

    #[test]
    fn seed_comes_from_the_commit() {
        assert_eq!(seed_of("0123456789abcdef0123456789abcdef01234567"), Some(0x0123_4567_89ab_cdef));
        assert_eq!(seed_of("abc"), None);
        assert_eq!(seed_of("zzzzzzzzzzzzzzzzzzzz"), None);
    }

    #[test]
    fn audit_command_runs_the_lines_tests() {
        let e = parse_line("rig: Apple M7 | commit 0123456789ab | suite 0123456789abcdef | tests alpha p-f, beta ei | 1/3 pass").unwrap();
        assert_eq!(
            audit_command(&e, Some(&plan())),
            "git switch --detach 0123456789ab && cargo xtask suite run --launch --spots alpha,beta --tests alpha:sanity,alpha:flick,beta:sanity,beta:misses"
        );
        // Without the commit's spots.toml, only the spots.
        assert_eq!(audit_command(&e, None), "git switch --detach 0123456789ab && cargo xtask suite run --launch --spots alpha,beta");
    }
}
