//! `cargo xtask names`: the system functions the game asked for that we do
//! not implement yet, gathered from its run logs and sorted into a Markdown
//! list. Apple's on-device model (the `fm` CLI) guesses each name's area,
//! purpose and priority; its answers are cached and always marked as
//! guesses. The Neural Engine is shared with the game's upscaler, so `fm`
//! only runs while holding Sommelier's run lock.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const AREAS: [&str; 9] = [
    "graphics", "audio", "input", "file", "network", "threading", "memory", "system", "other",
];
const LEVELS: [&str; 3] = ["high", "medium", "low"];
/// Names per `fm` call: the on-device model has a 4096-token context, and
/// each name brings up to two log lines.
const BATCH: usize = 6;
/// Log lines kept per name, and their length in a prompt.
const SAMPLES: usize = 2;
const SAMPLE_CHARS: usize = 160;

pub struct Args {
    pub runs: usize,
    pub dry_run: bool,
    pub out: Option<PathBuf>,
    pub wait: u64,
}

/// One missing function: the module or DLL it was asked from, and its name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub module: String,
    pub name: String,
}

impl Key {
    fn id(&self) -> String {
        if self.module.is_empty() {
            self.name.clone()
        } else {
            format!("{}!{}", self.module, self.name)
        }
    }
}

#[derive(Debug, Default)]
pub struct Seen {
    /// How the log reported it (unbound import, GetProcAddress, ...).
    pub kind: &'static str,
    pub hits: usize,
    pub runs: BTreeSet<String>,
    pub samples: Vec<String>,
}

/// The model's answer for one name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guess {
    pub area: String,
    pub purpose: String,
    pub priority: String,
    pub confidence: String,
}

pub fn run(args: Args) -> Result<()> {
    let runs_dir = crate::suite::game::game_out().join("runs");
    let (found, logs) = collect(&runs_dir, args.runs)?;
    let cache_path = cache_path();
    let mut cache = load_cache(&cache_path);
    let todo: Vec<&Key> = found.keys().filter(|k| !cache.contains_key(&k.id())).collect();

    let mut note = Vec::new();
    let mut unparsed = 0;
    if args.dry_run {
        print_dry_run(&found, &todo, cache.len(), logs);
        return Ok(());
    }
    if !todo.is_empty() {
        match ask_all(&found, &todo, args.wait) {
            Ok(asked) => {
                unparsed = asked.unparsed;
                note.extend(asked.note);
                if !asked.guesses.is_empty() {
                    for (k, g) in asked.guesses {
                        cache.insert(k.id(), g);
                    }
                    save_cache(&cache_path, &cache)?;
                }
            }
            Err(e) => note.push(format!("not classified: {e:#}")),
        }
    }
    for n in &note {
        eprintln!("names: {n}");
    }
    let text = markdown(&found, &cache, logs, args.runs, unparsed, &note);
    match &args.out {
        Some(path) => {
            std::fs::write(path, &text).with_context(|| format!("writing {}", path.display()))?;
            eprintln!("names: wrote {}", path.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn cache_path() -> PathBuf {
    home().join("Library/Caches/macbox-gdk/fm-names.json")
}

fn lock_path() -> PathBuf {
    std::env::var_os("SOMMELIER_RUNS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("projects/swarm/sommelier-runs"))
        .join(".lock")
}

/// The names in the `renderer.log` of the newest `n` run folders, and how
/// many logs were read.
pub fn collect(runs_dir: &Path, n: usize) -> Result<(BTreeMap<Key, Seen>, usize)> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(runs_dir)
        .with_context(|| format!("reading {}", runs_dir.display()))?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_dir())
        .collect();
    // Folders are named by start time (`20261209-215029`).
    dirs.sort();
    dirs.reverse();
    dirs.truncate(n);
    let mut found = BTreeMap::new();
    let mut logs = 0;
    for dir in dirs {
        let Ok(bytes) = std::fs::read(dir.join("renderer.log")) else { continue };
        logs += 1;
        let run = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        scan(&String::from_utf8_lossy(&bytes), &run, &mut found);
    }
    Ok((found, logs))
}

/// Adds every missing name in `log` to `found`.
pub fn scan(log: &str, run: &str, found: &mut BTreeMap<Key, Seen>) {
    for raw in log.lines() {
        let line = strip_ansi(raw);
        let Some((kind, key)) = parse_line(&line) else { continue };
        let seen = found.entry(key).or_default();
        seen.kind = kind;
        seen.hits += 1;
        seen.runs.insert(run.to_owned());
        let sample = line.trim().to_owned();
        if seen.samples.len() < SAMPLES && !seen.samples.contains(&sample) {
            seen.samples.push(sample);
        }
    }
}

/// Removes ANSI escape sequences (`ESC [ ... letter`).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// A `tracing` line: `<time> <LEVEL> <target>: <message> key=value ...`.
struct Event<'a> {
    level: &'a str,
    target: &'a str,
    /// Message and fields.
    rest: &'a str,
}

fn event(line: &str) -> Option<Event<'_>> {
    let mut it = line.trim_start().splitn(2, ' ');
    let time = it.next()?;
    if !(time.len() > 20 && time.as_bytes()[4] == b'-' && time.ends_with('Z')) {
        return None;
    }
    let rest = it.next()?.trim_start();
    let (level, rest) = rest.split_once(' ')?;
    if !["ERROR", "WARN", "INFO", "DEBUG", "TRACE"].contains(&level) {
        return None;
    }
    let (target, rest) = rest.trim_start().split_once(": ")?;
    Some(Event { level, target, rest })
}

/// The message of an event's text, without its `key=value` fields.
fn message(rest: &str) -> &str {
    let mut end = rest.len();
    for (i, _) in rest.match_indices(' ') {
        let word = &rest[i + 1..];
        if let Some(eq) = word.find('=') {
            let key = &word[..eq];
            if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                end = i;
                break;
            }
        }
    }
    rest[..end].trim()
}

/// The value of field `key` in an event's text; quotes are removed.
fn field(rest: &str, key: &str) -> Option<String> {
    let pat = format!(" {key}=");
    let start = rest.find(&pat)? + pat.len();
    let value = &rest[start..];
    if let Some(quoted) = value.strip_prefix('"') {
        return Some(quoted.split('"').next().unwrap_or("").to_owned());
    }
    Some(value.split(' ').next().unwrap_or("").to_owned())
}

fn key(module: impl Into<String>, name: impl Into<String>) -> Key {
    Key { module: module.into(), name: name.into() }
}

/// Recognises the lines that report a missing system function.
pub fn parse_line(line: &str) -> Option<(&'static str, Key)> {
    // `gdk-run` lists imports it could not bind: `  missing      dll!symbol`.
    if let Some(rest) = line.trim_start().strip_prefix("missing ") {
        let (dll, symbol) = rest.trim().split_once('!')?;
        if !dll.contains(' ') && !symbol.is_empty() && !symbol.contains(' ') {
            return Some(("unbound import", key(dll, symbol)));
        }
        return None;
    }
    let e = event(line)?;
    if e.level != "WARN" && e.level != "ERROR" {
        return None;
    }
    let msg = message(e.rest);
    let found = match msg {
        m if m.starts_with("unimplemented import called") => {
            ("unimplemented import", key(field(e.rest, "dll")?, field(e.rest, "symbol")?))
        }
        "GetProcAddress: not implemented" => {
            ("GetProcAddress", key(field(e.rest, "module")?, field(e.rest, "name")?))
        }
        "GetProcAddress by ordinal" => (
            "GetProcAddress",
            key(field(e.rest, "module")?, format!("#{}", field(e.rest, "ordinal")?)),
        ),
        "runtime method not implemented" => (
            "runtime method",
            key(field(e.rest, "area")?, format!("method at {}", field(e.rest, "slot")?)),
        ),
        "runtime API area not implemented" => {
            ("runtime area", key("runtime", field(e.rest, "provider")?))
        }
        m if m.contains(" is missing from the host ") => {
            let (name, host) = m.split_once(" is missing from the host ")?;
            ("missing from host", key(host, name))
        }
        m if m.contains("not implemented") || m.contains("unimplemented") || m.contains("unknown interface") => {
            ("not implemented", key(e.target, m))
        }
        _ => return None,
    };
    Some(found)
}

pub fn load_cache(path: &Path) -> BTreeMap<String, Guess> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_cache(path: &Path, cache: &BTreeMap<String, Guess>) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(cache)?).with_context(|| format!("writing {}", path.display()))
}

const INSTRUCTIONS: &str = "You sort functions that a game on an emulated games console asked the emulator for, \
which the emulator does not implement yet. For each numbered item give: area; purpose, one short sentence on what \
the function does; priority, how much implementing it likely matters for the game to run correctly; confidence, \
how sure you are. Answer every item, with its id.";

/// The prompt for one batch: name, module and a couple of log lines each.
pub fn prompt(found: &BTreeMap<Key, Seen>, batch: &[&Key]) -> String {
    let mut p = String::new();
    for (i, k) in batch.iter().enumerate() {
        let _ = writeln!(p, "id {}: name {}; module {}", i + 1, k.name, if k.module.is_empty() { "?" } else { &k.module });
        for s in &found[*k].samples {
            let s: String = s.chars().take(SAMPLE_CHARS).collect();
            let _ = writeln!(p, "  log: {s}");
        }
    }
    p
}

/// The structured-output schema, in the form `fm schema object` writes,
/// with the allowed values of each choice.
pub fn schema() -> serde_json::Value {
    let choice = |values: &[&str], text: &str| serde_json::json!({ "type": "string", "enum": values, "description": text });
    serde_json::json!({
        "title": "Answers",
        "type": "object",
        "additionalProperties": false,
        "required": ["items"],
        "x-order": ["items"],
        "properties": { "items": { "type": "array", "items": { "$ref": "#/$defs/Item" } } },
        "$defs": { "Item": {
            "title": "Item",
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "area", "purpose", "priority", "confidence"],
            "x-order": ["id", "area", "purpose", "priority", "confidence"],
            "properties": {
                "id": { "type": "integer", "description": "the item's id" },
                "area": choice(&AREAS, "the area the function belongs to"),
                "purpose": { "type": "string", "description": "one short sentence" },
                "priority": choice(&LEVELS, "how much it likely matters"),
                "confidence": choice(&LEVELS, "how sure you are"),
            },
        } },
    })
}

#[derive(Deserialize)]
struct Answers {
    items: Vec<Answer>,
}

#[derive(Deserialize)]
struct Answer {
    id: serde_json::Value,
    #[serde(default)]
    area: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    priority: String,
    #[serde(default)]
    confidence: String,
}

/// Matches a model answer to its batch. Returns the guesses that parsed
/// and how many names of the batch got no usable answer.
pub fn parse_answer<'a>(text: &str, batch: &[&'a Key]) -> (Vec<(&'a Key, Guess)>, usize) {
    let json = match (text.find('{'), text.rfind('}')) {
        (Some(a), Some(b)) if a < b => &text[a..=b],
        _ => return (Vec::new(), batch.len()),
    };
    let Ok(answers) = serde_json::from_str::<Answers>(json) else {
        return (Vec::new(), batch.len());
    };
    let mut got: BTreeMap<usize, Guess> = BTreeMap::new();
    for a in answers.items {
        let id = match &a.id {
            serde_json::Value::Number(n) => n.as_u64().map(|n| n as usize),
            serde_json::Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        let Some(id) = id.filter(|&i| (1..=batch.len()).contains(&i)) else { continue };
        let pick = |s: &str, allowed: &[&str]| {
            let s = s.trim().to_ascii_lowercase();
            allowed.contains(&s.as_str()).then_some(s)
        };
        let (Some(area), Some(priority), Some(confidence)) =
            (pick(&a.area, &AREAS), pick(&a.priority, &LEVELS), pick(&a.confidence, &LEVELS))
        else {
            continue;
        };
        let purpose = a.purpose.split_whitespace().collect::<Vec<_>>().join(" ");
        if purpose.is_empty() {
            continue;
        }
        got.entry(id).or_insert(Guess { area, purpose, priority, confidence });
    }
    let missing = batch.len() - got.len();
    (got.into_iter().map(|(id, g)| (batch[id - 1], g)).collect(), missing)
}

struct Asked<'a> {
    guesses: Vec<(&'a Key, Guess)>,
    unparsed: usize,
    note: Vec<String>,
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// Asks `fm` about every name in `todo`, holding the run lock.
fn ask_all<'a>(found: &BTreeMap<Key, Seen>, todo: &[&'a Key], wait: u64) -> Result<Asked<'a>> {
    if !on_path("fm") {
        bail!("the `fm` command is not on PATH (it comes with macOS 27)");
    }
    let dir = std::env::temp_dir().join(format!("xtask-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let schema_file = dir.join("schema.json");
    std::fs::write(&schema_file, serde_json::to_vec_pretty(&schema())?)?;

    let lock = RunLock::take(&lock_path(), Duration::from_secs(wait), game_running)?;
    let mut asked = Asked { guesses: Vec::new(), unparsed: 0, note: Vec::new() };
    let batches: Vec<&[&Key]> = todo.chunks(BATCH).collect();
    for (i, batch) in batches.iter().enumerate() {
        eprintln!("names: asking fm about {} names ({}/{})", batch.len(), i + 1, batches.len());
        let out = Command::new("fm")
            .args(["respond", "--no-stream", "--greedy", "--schema"])
            .arg(&schema_file)
            .args(["--instructions", INSTRUCTIONS])
            .arg(prompt(found, batch))
            .output();
        let out = match out {
            Ok(o) => o,
            Err(e) => {
                asked.note.push(format!("could not start fm: {e}; {} names not classified", unasked(&batches[i..])));
                break;
            }
        };
        if !out.status.success() {
            let why = strip_ansi(&String::from_utf8_lossy(&out.stderr));
            let why = why.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no message").to_owned();
            asked.note.push(format!(
                "fm failed ({}): {why}; {} names not classified",
                out.status,
                unasked(&batches[i..])
            ));
            break;
        }
        let text = strip_ansi(&String::from_utf8_lossy(&out.stdout));
        let (guesses, missing) = parse_answer(&text, batch);
        asked.unparsed += missing;
        asked.guesses.extend(guesses);
    }
    drop(lock);
    let _ = std::fs::remove_dir_all(&dir);
    if asked.unparsed > 0 {
        asked.note.push(format!("{} names got no usable answer from the model (output did not parse)", asked.unparsed));
    }
    Ok(asked)
}

fn unasked(batches: &[&[&Key]]) -> usize {
    batches.iter().map(|b| b.len()).sum()
}

/// Sommelier's run lock: a folder with `pid`, `label` and `secs`, taken with
/// `mkdir` and taken over from an owner that is gone, as `gate.sh` does.
pub struct RunLock {
    dir: PathBuf,
}

const LABEL: &str = "fm-names";
const SECS: u64 = 300;

fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

fn game_running() -> bool {
    Command::new("pgrep").args(["-f", "gdk-run[.]exe"]).stdout(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

impl RunLock {
    /// Waits up to `wait` for the lock, and while `game_running` says so.
    pub fn take(dir: &Path, wait: Duration, game_running: fn() -> bool) -> Result<RunLock> {
        let start = Instant::now();
        let mut said = None;
        loop {
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
            }
            let why = match std::fs::create_dir(dir) {
                Ok(()) => {
                    let lock = RunLock { dir: dir.to_owned() };
                    std::fs::write(dir.join("pid"), format!("{}\n", std::process::id()))?;
                    std::fs::write(dir.join("label"), format!("{LABEL}\n"))?;
                    std::fs::write(dir.join("secs"), format!("{SECS}\n"))?;
                    if !game_running() {
                        return Ok(lock);
                    }
                    drop(lock);
                    "the game is running".to_owned()
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default().trim().to_owned();
                    let owner = read("pid");
                    if !owner.is_empty() && !alive(&owner) {
                        let _ = std::fs::remove_dir_all(dir);
                        continue;
                    }
                    // A folder without a pid for long is left over.
                    let age = std::fs::metadata(dir)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .unwrap_or_default();
                    if owner.is_empty() && age > Duration::from_secs(60) {
                        let _ = std::fs::remove_dir_all(dir);
                        continue;
                    }
                    format!("the run lock {} is held by '{}' (pid {owner})", dir.display(), read("label"))
                }
                Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
            };
            if start.elapsed() >= wait {
                bail!(
                    "gave up after {} s: {why}; fm shares the Neural Engine with the game, so it does not run meanwhile",
                    wait.as_secs()
                );
            }
            if said.as_ref() != Some(&why) {
                eprintln!("names: waiting (up to {} s): {why}", wait.as_secs());
                said = Some(why);
            }
            sleep(Duration::from_secs(5).min(wait.saturating_sub(start.elapsed()).max(Duration::from_millis(100))));
        }
    }
}

impl Drop for RunLock {
    fn drop(&mut self) {
        let mine = std::fs::read_to_string(self.dir.join("pid")).is_ok_and(|p| p.trim() == std::process::id().to_string());
        if mine {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn rank(level: &str) -> usize {
    LEVELS.iter().position(|l| *l == level).unwrap_or(LEVELS.len())
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|")
}

/// The Markdown list: grouped by area, by priority then frequency.
pub fn markdown(
    found: &BTreeMap<Key, Seen>,
    cache: &BTreeMap<String, Guess>,
    logs: usize,
    runs: usize,
    unparsed: usize,
    note: &[String],
) -> String {
    let mut md = String::from("# Unimplemented system functions\n\n");
    let hits: usize = found.values().map(|s| s.hits).sum();
    let classified = found.keys().filter(|k| cache.contains_key(&k.id())).count();
    let _ = writeln!(
        md,
        "From the `renderer.log` of the newest {runs} run folders ({logs} logs read): {} distinct names, {hits} log lines. \
         {classified} names classified, {} not.\n",
        found.len(),
        found.len() - classified
    );
    let _ = writeln!(
        md,
        "Area, purpose, priority and confidence are guesses by Apple's on-device model (`fm`), marked *(model guess)*. \
         Check them before acting on them.\n"
    );
    if unparsed > 0 {
        let _ = writeln!(md, "Model output that did not parse: {unparsed} names.\n");
    }
    for n in note {
        let _ = writeln!(md, "Note: {n}\n");
    }
    if found.is_empty() {
        md.push_str("No missing or unimplemented functions in these logs.\n");
        return md;
    }
    let sort = |v: &mut Vec<(&Key, &Seen, Option<&Guess>)>| {
        v.sort_by(|a, b| {
            let pa = a.2.map_or(LEVELS.len(), |g| rank(&g.priority));
            let pb = b.2.map_or(LEVELS.len(), |g| rank(&g.priority));
            pa.cmp(&pb).then(b.1.hits.cmp(&a.1.hits)).then(b.1.runs.len().cmp(&a.1.runs.len())).then(a.0.cmp(b.0))
        });
    };
    for area in AREAS {
        let mut rows: Vec<_> = found
            .iter()
            .filter_map(|(k, s)| cache.get(&k.id()).filter(|g| g.area == area).map(|g| (k, s, Some(g))))
            .collect();
        if rows.is_empty() {
            continue;
        }
        sort(&mut rows);
        let _ = writeln!(md, "## {area} *(model guess)* ({} names)\n", rows.len());
        md.push_str("| Name | Module | Reported as | Hits | Runs | Priority *(model guess)* | Confidence *(model guess)* | Purpose *(model guess)* |\n");
        md.push_str("|---|---|---|---|---|---|---|---|\n");
        for (k, s, g) in rows {
            let g = g.expect("classified rows carry a guess");
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | {} | {} | {} | {} | {} |",
                cell(&k.name),
                cell(&k.module),
                s.kind,
                s.hits,
                s.runs.len(),
                g.priority,
                g.confidence,
                cell(&g.purpose)
            );
        }
        md.push('\n');
    }
    let mut rest: Vec<_> = found.iter().filter(|(k, _)| !cache.contains_key(&k.id())).map(|(k, s)| (k, s, None)).collect();
    if !rest.is_empty() {
        sort(&mut rest);
        let _ = writeln!(md, "## Not classified ({} names)\n", rest.len());
        md.push_str("| Name | Module | Reported as | Hits | Runs |\n|---|---|---|---|---|\n");
        for (k, s, _) in rest {
            let _ = writeln!(md, "| `{}` | {} | {} | {} | {} |", cell(&k.name), cell(&k.module), s.kind, s.hits, s.runs.len());
        }
        md.push('\n');
    }
    md
}

fn print_dry_run(found: &BTreeMap<Key, Seen>, todo: &[&Key], cached: usize, logs: usize) {
    println!("{} distinct names in {logs} logs; {} already in the cache ({cached} entries), {} to ask.", found.len(), found.len() - todo.len(), todo.len());
    for (k, s) in found {
        println!("  {} ({}): {} hits in {} runs", k.id(), s.kind, s.hits, s.runs.len());
    }
    let batches: Vec<&[&Key]> = todo.chunks(BATCH).collect();
    if batches.is_empty() {
        println!("Nothing to ask fm.");
        return;
    }
    println!("\nWould call fm {} times (holding the run lock {}), with these instructions:\n{INSTRUCTIONS}", batches.len(), lock_path().display());
    for (i, b) in batches.iter().enumerate() {
        println!("\nPrompt {}:\n{}", i + 1, prompt(found, b));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
msync: up and running.
\u{1b}[2m2026-01-02T03:04:05.000001Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m \u{1b}[2mgdk_hle::modules::kernel\u{1b}[0m\u{1b}[2m:\u{1b}[0m GetProcAddress: not implemented \u{1b}[3mmodule\u{1b}[0m\u{1b}[2m=\u{1b}[0mfakeapi.dll \u{1b}[3mname\u{1b}[0m\u{1b}[2m=\u{1b}[0mFrobnicateWidget
2026-01-02T03:04:06.000001Z  WARN gdk_hle::modules::kernel: GetProcAddress: not implemented module=fakeapi.dll name=FrobnicateWidget
2026-01-02T03:04:07.000001Z  WARN gdk_loader::thunks: unimplemented import called, returning 0 dll=madeup.dll symbol=MadeUpCall
2026-01-02T03:04:08.000001Z ERROR gdk_loader::thunks: unimplemented import called dll=madeup.dll symbol=OtherCall
2026-01-02T03:04:09.000001Z  WARN gdk_hle::modules::xgameruntime: runtime method not implemented area=FakeArea slot=0x18
2026-01-02T03:04:09.100001Z  WARN gdk_hle::modules::xgameruntime: runtime API area not implemented provider=FakeProvider iid=1234
2026-01-02T03:04:09.200001Z  WARN gdk_hle::modules::net: FakeSocketCall is missing from the host ws2_32
2026-01-02T03:04:09.300001Z  WARN gdk_hle::modules::fakeinput: fake dispatcher not implemented
2026-01-02T03:04:09.400001Z  WARN gdk_hle::modules::kernel: GetProcAddress by ordinal module=fakeapi.dll ordinal=7
2026-01-02T03:04:10.000001Z  INFO gdk_loader::windows: imports bound hle=9 host=48 missing=1
bound          fake.exe: 9 hle, 48 host, 0 title, 1 missing
  missing      fakeapi.dll!UnboundThing
2026-01-02T03:04:11.000001Z  WARN gdk_hle::modules::files: ReadFile failed n=1 error=38
";

    fn scanned() -> BTreeMap<Key, Seen> {
        let mut found = BTreeMap::new();
        scan(LOG, "run-a", &mut found);
        scan(LOG, "run-b", &mut found);
        found
    }

    #[test]
    fn strips_colour_codes() {
        assert_eq!(strip_ansi("\u{1b}[2mx\u{1b}[0m y\u{1b}[38;2;1;2;3mz"), "x yz");
    }

    #[test]
    fn finds_every_kind_of_missing_name() {
        let found = scanned();
        let ids: Vec<String> = found.keys().map(Key::id).collect();
        assert_eq!(
            ids,
            [
                "FakeArea!method at 0x18",
                "fakeapi.dll!#7",
                "fakeapi.dll!FrobnicateWidget",
                "fakeapi.dll!UnboundThing",
                "gdk_hle::modules::fakeinput!fake dispatcher not implemented",
                "madeup.dll!MadeUpCall",
                "madeup.dll!OtherCall",
                "runtime!FakeProvider",
                "ws2_32!FakeSocketCall",
            ]
        );
        let frob = &found[&key("fakeapi.dll", "FrobnicateWidget")];
        assert_eq!(frob.hits, 4);
        assert_eq!(frob.runs.len(), 2);
        assert_eq!(frob.samples.len(), 2);
        assert_eq!(frob.kind, "GetProcAddress");
        assert_eq!(found[&key("fakeapi.dll", "UnboundThing")].kind, "unbound import");
    }

    #[test]
    fn ignores_ordinary_lines() {
        for line in [
            "bound          fake.exe: 9 hle, 48 host, 0 title, 0 missing",
            "2026-01-02T03:04:10.000001Z  INFO gdk_loader::windows: imports bound hle=9 host=48 missing=0",
            "2026-01-02T03:04:10.000001Z  INFO x: something not implemented",
            "missing dlls   none",
        ] {
            assert!(parse_line(line).is_none(), "{line}");
        }
    }

    #[test]
    fn reads_quoted_fields() {
        let rest = "a thing happened kind=\"two words\" n=3";
        assert_eq!(message(rest), "a thing happened");
        assert_eq!(field(rest, "kind").as_deref(), Some("two words"));
        assert_eq!(field(rest, "n").as_deref(), Some("3"));
    }

    fn keys() -> Vec<Key> {
        vec![key("fakeapi.dll", "FrobnicateWidget"), key("madeup.dll", "MadeUpCall"), key("madeup.dll", "OtherCall")]
    }

    #[test]
    fn matches_model_answers_by_id() {
        let keys = keys();
        let batch: Vec<&Key> = keys.iter().collect();
        let text = r#"Here you go: {"items": [
            {"id": 2, "area": "Audio", "purpose": "Plays  a made-up sound.", "priority": "low", "confidence": "medium"},
            {"id": "1", "area": "graphics", "purpose": "Draws a widget.", "priority": "high", "confidence": "high"},
            {"id": 3, "area": "spaceships", "purpose": "?", "priority": "high", "confidence": "low"},
            {"id": 9, "area": "audio", "purpose": "x", "priority": "low", "confidence": "low"}
        ]}"#;
        let (got, missing) = parse_answer(text, &batch);
        assert_eq!(missing, 1);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, &keys[0]);
        assert_eq!(got[0].1.area, "graphics");
        assert_eq!(got[1].1, Guess {
            area: "audio".into(),
            purpose: "Plays a made-up sound.".into(),
            priority: "low".into(),
            confidence: "medium".into()
        });
    }

    #[test]
    fn counts_output_that_does_not_parse() {
        let keys = keys();
        let batch: Vec<&Key> = keys.iter().collect();
        for text in ["", "I cannot help with that.", "{\"items\": [ {\"id\": 1,", "{\"answers\": []}"] {
            let (got, missing) = parse_answer(text, &batch);
            assert!(got.is_empty());
            assert_eq!(missing, 3, "{text}");
        }
    }

    #[test]
    fn prompt_names_module_and_log_lines() {
        let found = scanned();
        let k = key("madeup.dll", "MadeUpCall");
        let p = prompt(&found, &[&k]);
        assert!(p.starts_with("id 1: name MadeUpCall; module madeup.dll\n  log: "));
        assert_eq!(p.lines().count(), 2);
    }

    #[test]
    fn schema_lists_the_choices() {
        let s = schema();
        let item = &s["$defs"]["Item"]["properties"];
        assert_eq!(item["area"]["enum"].as_array().unwrap().len(), AREAS.len());
        assert_eq!(item["priority"]["enum"][0], "high");
    }

    #[test]
    fn markdown_groups_by_area_and_sorts_by_priority_then_hits() {
        let found = scanned();
        let guess = |area: &str, priority: &str| Guess {
            area: area.into(),
            purpose: "Made-up purpose.".into(),
            priority: priority.into(),
            confidence: "low".into(),
        };
        let mut cache = BTreeMap::new();
        cache.insert("madeup.dll!MadeUpCall".to_owned(), guess("graphics", "low"));
        cache.insert("fakeapi.dll!FrobnicateWidget".to_owned(), guess("graphics", "low"));
        cache.insert("madeup.dll!OtherCall".to_owned(), guess("graphics", "high"));
        cache.insert("ws2_32!FakeSocketCall".to_owned(), guess("network", "medium"));
        let md = markdown(&found, &cache, 2, 10, 1, &["a note".to_owned()]);
        let graphics = md.find("## graphics *(model guess)* (3 names)").unwrap();
        let network = md.find("## network *(model guess)* (1 names)").unwrap();
        let rest = md.find("## Not classified (5 names)").unwrap();
        assert!(graphics < network && network < rest);
        let other = md.find("`OtherCall`").unwrap();
        let frob = md.find("`FrobnicateWidget`").unwrap();
        let made = md.find("`MadeUpCall`").unwrap();
        assert!(other < frob && frob < made, "high first, then more hits");
        assert!(md.contains("9 distinct names"));
        assert!(md.contains("4 names classified, 5 not"));
        assert!(md.contains("did not parse: 1 names"));
        assert!(md.contains("Note: a note"));
        assert!(md.contains("Priority *(model guess)*"));
    }

    #[test]
    fn markdown_says_when_nothing_is_missing() {
        let md = markdown(&BTreeMap::new(), &BTreeMap::new(), 3, 10, 0, &[]);
        assert!(md.contains("No missing or unimplemented functions"));
    }

    #[test]
    fn collect_reads_only_the_newest_runs() {
        let dir = tempfile::tempdir().unwrap();
        for (name, log) in [("20260101-000000", LOG), ("20260102-000000", ""), ("20260103-000000", "  missing      a.dll!B\n")] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::fs::write(dir.path().join(name).join("renderer.log"), log).unwrap();
        }
        let (found, logs) = collect(dir.path(), 2).unwrap();
        assert_eq!(logs, 2);
        assert_eq!(found.keys().map(Key::id).collect::<Vec<_>>(), ["a.dll!B"]);
    }

    #[test]
    fn lock_is_taken_released_and_taken_over_from_the_dead() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join(".lock");
        {
            let _held = RunLock::take(&lock, Duration::ZERO, || false).unwrap();
            assert_eq!(std::fs::read_to_string(lock.join("label")).unwrap(), "fm-names\n");
            assert_eq!(std::fs::read_to_string(lock.join("secs")).unwrap(), "300\n");
            // Held by a live pid (ours): a second taker gives up.
            let err = RunLock::take(&lock, Duration::ZERO, || false).err().unwrap().to_string();
            assert!(err.contains("held by 'fm-names'"), "{err}");
        }
        assert!(!lock.exists());
        // A lock whose owner is gone is taken over.
        std::fs::create_dir(&lock).unwrap();
        std::fs::write(lock.join("pid"), "999999\n").unwrap();
        let _held = RunLock::take(&lock, Duration::ZERO, || false).unwrap();
        assert_eq!(std::fs::read_to_string(lock.join("pid")).unwrap().trim(), std::process::id().to_string());
    }
}
