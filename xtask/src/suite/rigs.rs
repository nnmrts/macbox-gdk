//! Rigs: which Macs run the game how well. A run records the machine it ran
//! on (`machine` in results.json); `suite share` turns a run into one line
//! and sends it to the Sommelier hub (topic `rigs`); `suite rigs` reads the
//! shared lines back and prints a Markdown table.
//!
//! The line: `rig: CHIP (xP+yE CPU, z GPU) | N GB | macOS V (BUILD) |
//! window WxH | commit SHORT [dirty] | suite HASH | fps SPOT V, SPOT V |
//! N/M pass`. Fields are told apart by their shape, not their place, so
//! lines with fields missing or added still parse.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::game::game_out;

/// The longest line `share` sends.
pub const MAX_LINE: usize = 400;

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

/// The one-line summary of a run's results.json. Fails when the run has
/// no machine info (it was made before runs recorded it).
pub fn line(r: &Value) -> Result<String> {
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
    let sha = r["commit"].as_str().unwrap_or("unknown");
    let dirty = if r["dirty"] == true { " dirty" } else { "" };
    head.push(format!("commit {}{dirty}", sha.chars().take(7).collect::<String>()));
    if let Some(v) = r["suite_version"].as_str() {
        head.push(format!("suite {}", v.chars().take(8).collect::<String>()));
    }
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
    let build = |fps: &[String], more: usize| {
        let mut f = fps.join(", ");
        if more > 0 {
            f.push_str(&format!(" +{more} more"));
        }
        let mut parts = head.clone();
        if !f.is_empty() {
            parts.push(format!("fps {f}"));
        }
        parts.push(tail.clone());
        parts.join(" | ")
    };
    // Too long: spots from the end go, counted as `+N more`.
    let mut keep = fps.len();
    let mut out = build(&fps, 0);
    while out.chars().count() > MAX_LINE && keep > 0 {
        keep -= 1;
        out = build(&fps[..keep], fps.len() - keep);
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
    pub suite: Option<String>,
    pub fps: Vec<(String, Option<f64>)>,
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
            e.commit = Some(v.trim().to_owned());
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

/// The Markdown table: the newest entry per chip and commit (by message id
/// where there is one, else the later line), one column per spot's fps.
pub fn table(entries: &[Entry]) -> String {
    let mut order: Vec<(usize, &Entry)> = entries.iter().enumerate().collect();
    // Newest last: by id where both have one, else by position.
    order.sort_by(|a, b| match (a.1.id, b.1.id) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.0.cmp(&b.0),
    });
    let mut newest: BTreeMap<(String, String), &Entry> = BTreeMap::new();
    for (_, e) in order {
        newest.insert((e.chip.clone(), e.commit.clone().unwrap_or_default()), e);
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
    let mut head = vec!["Chip".to_owned(), "RAM".into(), "macOS".into(), "Window".into(), "Commit".into()];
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
        let mut cells = vec![e.chip.clone(), opt(&e.ram), opt(&e.macos), opt(&e.window), opt(&e.commit)];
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

/// The newest run folder under `base` that has a results.json.
pub fn newest_run(base: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.join("results.json").is_file())
        .collect();
    dirs.sort();
    dirs.pop()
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

const SETUP: &str = "To send it: put the `sommelier` client on PATH, and set SOMMELIER_URL (the hub, e.g. wss://HOST) and SOMMELIER_TOKEN_FILE (a file holding your member token; ask the hub's owner for one). See docs/sommelier.md.";

/// `suite share`: the line for a run (default: the newest), sent to the hub
/// with topic `rigs`, or only printed with `dry_run`.
pub fn share(run: Option<PathBuf>, dry_run: bool) -> Result<()> {
    let dir = match run {
        Some(d) => d,
        None => {
            let base = game_out().join("suite");
            newest_run(&base).with_context(|| format!("no run with a results.json in {}", base.display()))?
        }
    };
    let path = dir.join("results.json");
    let r: Value = serde_json::from_slice(&std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?)
        .with_context(|| format!("parsing {}", path.display()))?;
    if r["state"] != "done" {
        eprintln!("note: run {} is {}, not done", dir.display(), r["state"].as_str().unwrap_or("unknown"));
    }
    let l = line(&r)?;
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
        bail!("sommelier send failed: {}", String::from_utf8_lossy(&o.stderr).trim());
    }
    println!("{l}");
    println!("sent {}", String::from_utf8_lossy(&o.stdout).trim());
    Ok(())
}

/// `suite rigs`: the table from a file (`-`: stdin) or from the hub's log.
pub fn rigs(from: Option<PathBuf>) -> Result<()> {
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
    print!("{}", table(&entries));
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
        let l = line(&run()).unwrap();
        assert_eq!(
            l,
            "rig: Apple M9 Test (8P+4E CPU, 30 GPU) | 36 GB | macOS 99.1 (99A123) | window 1280x720 | commit 0123456 dirty | suite 01234567 | fps alpha 31.3, beta -, gamma 12 | 2/5 pass"
        );
        assert!(l.len() <= MAX_LINE);
    }

    #[test]
    fn line_needs_machine_info() {
        let mut r = run();
        r.as_object_mut().unwrap().remove("machine");
        assert!(line(&r).is_err());
    }

    #[test]
    fn long_lines_drop_spots() {
        let mut r = run();
        let spots: Vec<Value> = (0..60)
            .map(|i| json!({"id": format!("spot-number-{i}"), "tests": [{"kind": "sanity", "status": "pass", "value": 30.0}]}))
            .collect();
        r["spots"] = json!(spots);
        let l = line(&r).unwrap();
        assert!(l.chars().count() <= MAX_LINE, "{} chars", l.len());
        assert!(l.contains(" more | 60/60 pass"), "{l}");
        let e = parse_line(&l).unwrap();
        assert!(!e.fps.is_empty() && e.fps.len() < 60);
        assert!(e.fps.iter().all(|(s, v)| s.starts_with("spot-number-") && *v == Some(30.0)), "{:?}", e.fps);
        assert_eq!(e.pass, Some((60, 60)));
    }

    #[test]
    fn line_round_trips() {
        let e = parse_line(&line(&run()).unwrap()).unwrap();
        assert_eq!(e.chip, "Apple M9 Test (8P+4E CPU, 30 GPU)");
        assert_eq!(e.ram.as_deref(), Some("36 GB"));
        assert_eq!(e.macos.as_deref(), Some("99.1 (99A123)"));
        assert_eq!(e.window.as_deref(), Some("1280x720"));
        assert_eq!(e.commit.as_deref(), Some("0123456 dirty"));
        assert_eq!(e.suite.as_deref(), Some("01234567"));
        assert_eq!(e.fps, vec![("alpha".into(), Some(31.3)), ("beta".into(), None), ("gamma".into(), Some(12.0))]);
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
    fn table_keeps_the_newest_per_chip_and_commit() {
        let es = parse_input(
            &[
                r#"{"id": 9, "from": "b", "body": "rig: Apple M7 | 16 GB | commit aaaaaaa | fps a 25 | 1/1 pass"}"#,
                r#"{"id": 7, "from": "a", "body": "rig: Apple M7 | 16 GB | commit aaaaaaa | fps a 20 | 0/1 pass"}"#,
                r#"{"id": 10, "from": "c", "body": "rig: Apple M8 | 24 GB | commit bbbbbbb | fps a 40, b 35.5 | 2/2 pass"}"#,
            ]
            .join("\n"),
        );
        let t = table(&es);
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "| Chip | RAM | macOS | Window | Commit | a fps | b fps | Pass | From |");
        assert_eq!(lines[1], "|---|---|---|---|---|---|---|---|---|");
        assert_eq!(lines[2], "| Apple M7 | 16 GB | - | - | aaaaaaa | 25 | - | 1/1 | b |");
        assert_eq!(lines[3], "| Apple M8 | 24 GB | - | - | bbbbbbb | 40 | 35.5 | 2/2 | c |");
        assert_eq!(lines.len(), 4);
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
}
