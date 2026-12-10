//! `cargo xtask suite ratchet`: the gate's "no test got worse than main"
//! rule, and `suite override`: the owner's landing override.
//!
//! The baseline is a file on this Mac (machine-specific: fps, noise), not in
//! the repository. Per test (`spot:test`) it keeps the last `window` values
//! of each metric and the last `window` statuses, all from runs accepted on
//! main. A new run is worse when a metric lies beyond the worst baseline
//! value by more than the margin, or when it fails although it passed in
//! every baseline run. Accepted runs push old values out, so a fix tightens
//! the baseline once its values have filled the window.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::config::{Config, RatchetMargin};

/// Values kept per metric (and statuses per test) by default.
pub const WINDOW: usize = 10;
/// Fewer baseline values than this: the metric is still learning and only
/// reported. Also the fewest baseline statuses for the "always passed" rule.
pub const MIN_RUNS: usize = 3;
/// Accepted results files remembered (to skip accepting one twice).
const KEEP_ACCEPTED: usize = 200;

/// `check`'s exit codes besides 0 (not worse).
pub const EXIT_WORSE: i32 = 10;
pub const EXIT_INFRA: i32 = 11;
/// More of a run's tests contended than this share: the machine was busy,
/// the run cannot be judged.
pub const MAX_CONTENDED: f64 = 0.25;

#[derive(Subcommand)]
pub enum Cmd {
    /// Compare a run with the baseline. Exit 0: nothing worse; 10: worse;
    /// 11: could not judge (a test errored, the run did not finish, or the
    /// machine was busy).
    Check {
        results: PathBuf,
        /// The baseline file (default: $MACBOX_SUITE_BASELINE, else
        /// $SOMMELIER_RUNS/suite-baseline.json, else
        /// $GAME_OUT/suite/ratchet-baseline.json).
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// The largest share of contended tests that still gets judged.
        #[arg(long, default_value_t = MAX_CONTENDED)]
        max_contended: f64,
    },
    /// Add runs to the baseline (several files to seed it).
    Accept {
        #[arg(required = true)]
        results: Vec<PathBuf>,
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Values kept per metric from now on (default: the file's, else 10).
        #[arg(long)]
        window: Option<usize>,
    },
    /// Print the baseline.
    Show {
        #[arg(long)]
        baseline: Option<PathBuf>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Baseline {
    #[serde(default = "default_window")]
    pub window: usize,
    #[serde(default)]
    pub tests: BTreeMap<String, Entry>,
    #[serde(default)]
    pub accepted: Vec<Accepted>,
}

impl Default for Baseline {
    fn default() -> Self {
        Baseline { window: WINDOW, tests: BTreeMap::new(), accepted: Vec::new() }
    }
}

fn default_window() -> usize {
    WINDOW
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub statuses: Vec<String>,
    #[serde(default)]
    pub metrics: BTreeMap<String, Vec<f64>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Accepted {
    pub file: String,
    pub started: String,
}

/// Which way a metric gets better, from the test's limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dir {
    /// Has a max: lower is better.
    Lower,
    /// Has a min: higher is better.
    Higher,
    /// Has both: leaving the baseline range either way is worse.
    Both,
    /// Has neither: only reported (the test's status still counts).
    None,
}

pub struct Metric {
    pub name: &'static str,
    pub value: Option<f64>,
    pub dir: Dir,
}

/// One test of a results.json.
pub struct Obs {
    pub id: String,
    pub status: String,
    /// Other processes were busy during the test (its `load`).
    pub contended: bool,
    pub metrics: Vec<Metric>,
}

/// The tests of a results.json with their metrics. `sanity` has two: `fps`
/// (its value, judged by min_fps) and `moving` (the motion measure, judged by
/// max_moving); every other kind has `value`, judged by min / max.
pub fn observations(results: &Value) -> Vec<Obs> {
    let mut out = Vec::new();
    for s in results["spots"].as_array().into_iter().flatten() {
        let sid = s["id"].as_str().unwrap_or("?");
        for t in s["tests"].as_array().into_iter().flatten() {
            let l = &t["limits"];
            let has = |k: &str| l[k].as_f64().is_some();
            let metrics = if t["kind"] == "sanity" {
                vec![
                    Metric { name: "fps", value: t["value"].as_f64(), dir: if has("min") { Dir::Higher } else { Dir::None } },
                    Metric {
                        name: "moving",
                        value: t["motion"]["value"].as_f64(),
                        dir: if has("max_moving") { Dir::Lower } else { Dir::None },
                    },
                ]
            } else {
                let dir = match (has("min"), has("max")) {
                    (true, true) => Dir::Both,
                    (true, false) => Dir::Higher,
                    (false, true) => Dir::Lower,
                    (false, false) => Dir::None,
                };
                vec![Metric { name: "value", value: t["value"].as_f64(), dir }]
            };
            out.push(Obs {
                id: format!("{sid}:{}", t["id"].as_str().unwrap_or("?")),
                status: t["status"].as_str().unwrap_or("error").to_owned(),
                contended: t["load"]["contended"] == true,
                metrics,
            });
        }
    }
    out
}

fn passing(status: &str) -> bool {
    status == "pass" || status == "info"
}

/// The margin beyond the worst baseline value, in spreads (max - min of the
/// baseline values), by how many values there are. Picked so that a run
/// with nothing changed lands beyond it about once in 250-1000 per metric
/// when values scatter normally: the worst of few values sits close to the
/// middle, so a small window needs a wide margin.
pub fn spread_factor(n: usize) -> f64 {
    match n {
        0..=3 => 6.0,
        4 => 3.0,
        5 => 2.0,
        6 | 7 => 1.5,
        _ => 1.0,
    }
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Ok,
    Better,
    Worse,
    Learning,
}

/// A value against its baseline values: the verdict, the margin used and
/// the baseline range.
pub fn judge(v: f64, vals: &[f64], dir: Dir, fixed: Option<f64>) -> (Verdict, f64, f64, f64) {
    let lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if vals.len() < MIN_RUNS {
        return (Verdict::Learning, 0.0, lo, hi);
    }
    let worst = match dir {
        Dir::Higher => lo,
        Dir::Lower => hi,
        _ => lo.abs().max(hi.abs()),
    };
    // A small floor (2 % of the worst value) for a metric that never moved.
    let margin = fixed.unwrap_or_else(|| (spread_factor(vals.len()) * (hi - lo)).max(0.02 * worst.abs()));
    let (worse, better) = match dir {
        Dir::Lower => (v > hi + margin, v < lo),
        Dir::Higher => (v < lo - margin, v > hi),
        Dir::Both => (v < lo - margin || v > hi + margin, false),
        Dir::None => (false, false),
    };
    let verdict = if worse {
        Verdict::Worse
    } else if better {
        Verdict::Better
    } else {
        Verdict::Ok
    };
    (verdict, margin, lo, hi)
}

#[derive(Debug, Default)]
pub struct Report {
    pub lines: Vec<String>,
    /// Metrics and statuses that got worse.
    pub worse: Vec<String>,
    /// Why the run cannot be judged (tests that errored, an unfinished run).
    pub infra: Vec<String>,
}

impl Report {
    fn line(&mut self, label: &str, value: &str, base: &str, verdict: &str) {
        self.lines.push(format!("{label:<28} {value:<10} {base:<40} {verdict}"));
    }

    pub fn exit_code(&self) -> i32 {
        if !self.worse.is_empty() {
            EXIT_WORSE
        } else if !self.infra.is_empty() {
            EXIT_INFRA
        } else {
            0
        }
    }
}

fn num(v: f64) -> String {
    format!("{}", (v * 10000.0).round() / 10000.0)
}

/// A margin set in spots.toml (`ratchet_margin`), by test id and metric.
pub type Margins<'a> = dyn Fn(&str, &str) -> Option<f64> + 'a;

pub fn margins_from(cfg: Option<&Config>) -> impl Fn(&str, &str) -> Option<f64> + '_ {
    move |id: &str, metric: &str| {
        let (sid, tid) = id.split_once(':')?;
        let t = cfg?.spots.iter().find(|s| s.id == sid)?.tests.iter().find(|t| t.id == tid)?;
        match t.ratchet_margin.as_ref()? {
            RatchetMargin::All(m) => Some(*m),
            RatchetMargin::Per(map) => map.get(metric).copied(),
        }
    }
}

pub fn check(base: &Baseline, results: &Value, margin: &Margins, max_contended: f64) -> Report {
    let mut r = Report::default();
    let state = results["state"].as_str().unwrap_or("unknown");
    if state != "done" {
        let err = results["error"].as_str().map(|e| format!(": {}", e.replace('\n', " "))).unwrap_or_default();
        r.infra.push(format!("the run ended {state}{err}"));
    }
    let obs = observations(results);
    if obs.is_empty() {
        r.infra.push("no tests in the results".into());
    }
    let busy: Vec<&str> = obs.iter().filter(|o| o.contended && o.status != "error").map(|o| o.id.as_str()).collect();
    if !busy.is_empty() && busy.len() as f64 > max_contended * obs.len() as f64 {
        r.infra.push(format!("machine busy: {} of {} tests contended ({})", busy.len(), obs.len(), busy.join(", ")));
    }
    for o in &obs {
        if o.status == "error" {
            r.line(&o.id, "-", "", "ERROR (could not run)");
            r.infra.push(format!("{} errored", o.id));
            continue;
        }
        if o.contended {
            for m in &o.metrics {
                r.line(&format!("{} {}", o.id, m.name), &m.value.map_or("-".into(), num), "", "contended, not judged");
            }
            continue;
        }
        let Some(e) = base.tests.get(&o.id) else {
            for m in &o.metrics {
                let v = m.value.map_or("-".into(), num);
                r.line(&format!("{} {}", o.id, m.name), &v, "no baseline", "new (learns on accept)");
            }
            continue;
        };
        for m in &o.metrics {
            let label = format!("{} {}", o.id, m.name);
            let Some(v) = m.value else { continue };
            if m.dir == Dir::None {
                r.line(&label, &num(v), "", "reported (no limit)");
                continue;
            }
            let vals = e.metrics.get(m.name).map_or(&[][..], Vec::as_slice);
            let (verdict, mg, lo, hi) = judge(v, vals, m.dir, margin(&o.id, m.name));
            let range = if vals.is_empty() {
                "no baseline".into()
            } else {
                format!("{}..{} ({} runs, margin {})", num(lo), num(hi), vals.len(), num(mg))
            };
            let word = match verdict {
                Verdict::Ok => "ok".to_owned(),
                Verdict::Better => "better".to_owned(),
                Verdict::Worse => {
                    r.worse.push(label.clone());
                    "WORSE".to_owned()
                }
                Verdict::Learning => format!("learning ({}/{MIN_RUNS} runs)", vals.len()),
            };
            r.line(&label, &num(v), &range, &word);
        }
        if !passing(&o.status) {
            let n = e.statuses.len();
            let passes = e.statuses.iter().filter(|s| passing(s)).count();
            let hist = format!("passed {passes} of {n} baseline runs");
            if n >= MIN_RUNS && passes == n {
                r.worse.push(format!("{} status", o.id));
                r.line(&format!("{} status", o.id), &o.status, &hist, "WORSE");
            } else {
                r.line(&format!("{} status", o.id), &o.status, &hist, "ok (fails in the baseline too)");
            }
        }
    }
    for id in base.tests.keys() {
        if !obs.iter().any(|o| &o.id == id) {
            r.line(id, "-", "", "not run");
        }
    }
    r
}

fn push_window<T>(v: &mut Vec<T>, x: T, window: usize) {
    v.push(x);
    let extra = v.len().saturating_sub(window);
    v.drain(..extra);
}

/// Adds a finished run's values and statuses (tests that errored or were
/// contended are left out). `key` names the run; a key accepted before is skipped.
pub fn accept(base: &mut Baseline, results: &Value, key: &str) -> Result<String> {
    let state = results["state"].as_str().unwrap_or("unknown");
    if state != "done" {
        bail!("{key}: the run ended {state}, not accepted");
    }
    if base.accepted.iter().any(|a| a.file == key) {
        return Ok(format!("{key}: accepted before, skipped"));
    }
    let w = base.window.max(1);
    let mut n = 0;
    for o in observations(results) {
        if o.status == "error" || o.contended {
            continue;
        }
        let e = base.tests.entry(o.id).or_default();
        push_window(&mut e.statuses, o.status, w);
        for m in o.metrics {
            if let Some(v) = m.value {
                push_window(e.metrics.entry(m.name.to_owned()).or_default(), v, w);
            }
        }
        n += 1;
    }
    push_window(
        &mut base.accepted,
        Accepted { file: key.to_owned(), started: results["started"].as_str().unwrap_or("").to_owned() },
        KEEP_ACCEPTED,
    );
    Ok(format!("{key}: {n} tests accepted"))
}

/// Trims every window to `base.window` (after the window shrank).
fn trim(base: &mut Baseline) {
    let w = base.window.max(1);
    for e in base.tests.values_mut() {
        let extra = e.statuses.len().saturating_sub(w);
        e.statuses.drain(..extra);
        for v in e.metrics.values_mut() {
            let extra = v.len().saturating_sub(w);
            v.drain(..extra);
        }
    }
}

pub fn default_path() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(p) = var("MACBOX_SUITE_BASELINE") {
        p
    } else if let Some(r) = var("SOMMELIER_RUNS") {
        r.join("suite-baseline.json")
    } else {
        super::game::game_out().join("suite/ratchet-baseline.json")
    }
}

pub fn load(path: &Path) -> Result<Baseline> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("reading {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Baseline::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn save(path: &Path, base: &Baseline) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(base)?)?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

fn read_results(path: &Path) -> Result<Value> {
    let b = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&b).with_context(|| format!("parsing {}", path.display()))
}

pub fn main(root: &Path, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Check { results, baseline, max_contended } => {
            let path = baseline.unwrap_or_else(default_path);
            let base = load(&path)?;
            let cfg = super::config::load(root).ok();
            let margins = margins_from(cfg.as_ref());
            let r = check(&base, &read_results(&results)?, &margins, max_contended);
            println!("ratchet: {} against {}", results.display(), path.display());
            for l in &r.lines {
                println!("  {l}");
            }
            match r.exit_code() {
                0 => println!("ratchet: nothing worse than the baseline"),
                EXIT_WORSE => println!("ratchet: worse than the baseline: {}", r.worse.join(", ")),
                _ => println!("ratchet: could not judge: {}", r.infra.join("; ")),
            }
            std::io::stdout().flush()?;
            std::process::exit(r.exit_code());
        }
        Cmd::Accept { results, baseline, window } => {
            let path = baseline.unwrap_or_else(default_path);
            let mut base = load(&path)?;
            if let Some(w) = window {
                base.window = w.max(1);
                trim(&mut base);
            }
            let mut failed = 0;
            for f in &results {
                let key = std::fs::canonicalize(f).unwrap_or_else(|_| f.clone()).display().to_string();
                match read_results(f).and_then(|v| accept(&mut base, &v, &key)) {
                    Ok(msg) => println!("ratchet: {msg}"),
                    Err(e) => {
                        println!("ratchet: {e:#}");
                        failed += 1;
                    }
                }
            }
            save(&path, &base)?;
            println!("ratchet: baseline {} ({} runs accepted in all)", path.display(), base.accepted.len());
            if failed > 0 {
                bail!("{failed} of {} files not accepted", results.len());
            }
            Ok(())
        }
        Cmd::Show { baseline } => {
            let path = baseline.unwrap_or_else(default_path);
            let base = load(&path)?;
            println!("{}: window {}, {} runs accepted", path.display(), base.window, base.accepted.len());
            if let Some(a) = base.accepted.last() {
                println!("last accepted: {} (started {})", a.file, a.started);
            }
            for (id, e) in &base.tests {
                let passes = e.statuses.iter().filter(|s| passing(s)).count();
                println!("{id}: passed {passes} of {}", e.statuses.len());
                for (m, vals) in &e.metrics {
                    let lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
                    let hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let list: Vec<String> = vals.iter().map(|v| num(*v)).collect();
                    println!("    {m}: {}..{} [{}]", num(lo), num(hi), list.join(", "));
                }
            }
            Ok(())
        }
    }
}

// The owner's override.

#[derive(Debug, PartialEq)]
pub enum Override {
    /// Run the suite (and accept its results), but pass.
    Run(String),
    /// Pass without running the suite.
    Skip(String),
}

/// A commit of the batch being gated, with its patch id (the same for a
/// commit and its rebased copy).
pub struct Commit {
    pub sha: String,
    pub patch_id: Option<String>,
}

/// The override file's lines against the batch's commits. A line is
/// `<sha> [skip] [comment]` (7 to 40 hex digits; `#` starts a comment line).
/// It matches when some batch commit's sha starts with it, or when `resolve`
/// finds the named commit and its patch id equals a batch commit's (the
/// branch's commit before the lander rebased it). The last matching line
/// decides.
pub fn match_override(text: &str, commits: &[Commit], resolve: &mut dyn FnMut(&str) -> Option<String>) -> Option<Override> {
    let mut found = None;
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let Some(sha) = w.next().map(str::to_ascii_lowercase) else { continue };
        if !(7..=40).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let skip = w.next() == Some("skip");
        let hit = commits.iter().any(|c| c.sha.starts_with(&sha))
            || resolve(&sha).is_some_and(|p| commits.iter().any(|c| c.patch_id.as_deref() == Some(p.as_str())));
        if hit {
            found = Some(if skip { Override::Skip(sha) } else { Override::Run(sha) });
        }
    }
    found
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).current_dir(root).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// `git patch-id --stable` of one commit (none for a merge or an empty one).
fn patch_id(root: &Path, sha: &str) -> Option<String> {
    let diff = Command::new("git").args(["diff-tree", "-p", "--no-color", sha]).current_dir(root).output().ok()?;
    let mut p = Command::new("git")
        .args(["patch-id", "--stable"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    p.stdin.take()?.write_all(&diff.stdout).ok()?;
    let o = p.wait_with_output().ok()?;
    String::from_utf8_lossy(&o.stdout).split_whitespace().next().map(str::to_owned)
}

/// The batch's commits: `<base>..HEAD` (at most 200), or HEAD alone when
/// `base` does not resolve.
pub fn batch(root: &Path, base: &str) -> Result<Vec<Commit>> {
    let head = git(root, &["rev-parse", "HEAD"]).context("git rev-parse HEAD")?;
    let mut shas = git(root, &["merge-base", "HEAD", base])
        .and_then(|b| git(root, &["rev-list", "--max-count=200", &format!("{b}..HEAD")]))
        .map(|l| l.lines().map(str::to_owned).collect::<Vec<_>>())
        .unwrap_or_default();
    if !shas.contains(&head) {
        shas.insert(0, head);
    }
    Ok(shas.into_iter().map(|sha| Commit { patch_id: patch_id(root, &sha), sha }).collect())
}

/// `suite override`: prints `run <sha>`, `skip <sha>` or `none`.
pub fn override_main(root: &Path, file: &Path, base: &str) -> Result<()> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let commits = if text.trim().is_empty() { Vec::new() } else { batch(root, base)? };
    let mut resolve = |sha: &str| {
        let full = git(root, &["rev-parse", "--verify", "--quiet", &format!("{sha}^{{commit}}")])?;
        patch_id(root, &full)
    };
    match match_override(&text, &commits, &mut resolve) {
        Some(Override::Run(s)) => println!("run {s}"),
        Some(Override::Skip(s)) => println!("skip {s}"),
        None => println!("none"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test(spot: &str, id: &str, kind: &str, status: &str, value: Option<f64>, limits: Value) -> (String, Value) {
        let mut t = json!({"id": id, "kind": kind, "status": status, "limits": limits});
        if let Some(v) = value {
            t["value"] = json!(v);
        }
        (spot.to_owned(), t)
    }

    fn results(tests: Vec<(String, Value)>) -> Value {
        let mut spots: Vec<Value> = Vec::new();
        for (s, t) in tests {
            match spots.iter_mut().find(|x| x["id"] == s.as_str()) {
                Some(x) => x["tests"].as_array_mut().unwrap().push(t),
                None => spots.push(json!({"id": s, "tests": [t]})),
            }
        }
        json!({"state": "done", "started": "now", "spots": spots})
    }

    fn lower(v: f64) -> (String, Value) {
        test("a", "spikes", "spikes", "pass", Some(v), json!({"max": 10.0}))
    }

    fn higher(v: f64, status: &str) -> (String, Value) {
        test("a", "light", "light_switch", status, Some(v), json!({"min": 8.0}))
    }

    fn sanity(fps: f64, moving: f64, status: &str) -> (String, Value) {
        let (s, mut t) = test("a", "sanity", "sanity", status, Some(fps), json!({"min": 10.0, "max_moving": 0.8}));
        t["motion"] = json!({"value": moving});
        (s, t)
    }

    fn seeded(runs: &[Vec<(String, Value)>]) -> Baseline {
        let mut b = Baseline::default();
        for (i, r) in runs.iter().enumerate() {
            accept(&mut b, &results(r.clone()), &format!("run{i}")).unwrap();
        }
        b
    }

    fn none(_: &str, _: &str) -> Option<f64> {
        None
    }

    #[test]
    fn directions_from_limits() {
        let r = results(vec![lower(1.0), higher(9.0, "pass"), sanity(14.0, 0.5, "pass"), test("a", "probe", "water_probe", "pass", Some(0.0), json!({}))]);
        let o = observations(&r);
        assert_eq!(o[0].metrics[0].dir, Dir::Lower);
        assert_eq!(o[1].metrics[0].dir, Dir::Higher);
        assert_eq!((o[2].metrics[0].name, o[2].metrics[0].dir), ("fps", Dir::Higher));
        assert_eq!((o[2].metrics[1].name, o[2].metrics[1].dir, o[2].metrics[1].value), ("moving", Dir::Lower, Some(0.5)));
        assert_eq!(o[3].metrics[0].dir, Dir::None);
    }

    #[test]
    fn lower_is_better_margin() {
        // Baseline 2..4 over 10 runs: margin 1 spread = 2, so up to 6 is fine.
        let runs: Vec<_> = (0..10).map(|i| vec![lower(2.0 + (i % 3) as f64)]).collect();
        let b = seeded(&runs);
        assert!(check(&b, &results(vec![lower(5.9)]), &none, MAX_CONTENDED).worse.is_empty());
        assert_eq!(check(&b, &results(vec![lower(6.1)]), &none, MAX_CONTENDED).worse, vec!["a:spikes value"]);
        let r = check(&b, &results(vec![lower(1.0)]), &none, MAX_CONTENDED);
        assert!(r.worse.is_empty() && r.lines[0].ends_with("better"));
        // A margin from spots.toml replaces the computed one.
        let tight = |_: &str, _: &str| Some(0.5);
        assert_eq!(check(&b, &results(vec![lower(4.6)]), &tight, MAX_CONTENDED).exit_code(), EXIT_WORSE);
    }

    #[test]
    fn higher_is_better_and_sanity_metrics() {
        let runs: Vec<_> = (0..10).map(|i| vec![higher(10.0 + (i % 2) as f64, "pass"), sanity(14.0 + (i % 2) as f64, 0.4 + 0.1 * (i % 2) as f64, "pass")]).collect();
        let b = seeded(&runs);
        // Light 10..11 (margin 1): 9.1 fine, 8.9 worse.
        assert!(check(&b, &results(vec![higher(9.1, "pass")]), &none, MAX_CONTENDED).worse.is_empty());
        assert_eq!(check(&b, &results(vec![higher(8.9, "pass")]), &none, MAX_CONTENDED).worse, vec!["a:light value"]);
        // Sanity: fps 14..15, moving 0.4..0.5 (margin 0.1).
        assert!(check(&b, &results(vec![sanity(13.5, 0.55, "pass")]), &none, MAX_CONTENDED).worse.is_empty());
        assert_eq!(check(&b, &results(vec![sanity(14.0, 0.65, "pass")]), &none, MAX_CONTENDED).worse, vec!["a:sanity moving"]);
        assert_eq!(check(&b, &results(vec![sanity(12.0, 0.4, "pass")]), &none, MAX_CONTENDED).worse, vec!["a:sanity fps"]);
    }

    #[test]
    fn small_window_needs_wider_margin() {
        assert_eq!(judge(4.9, &[2.0, 2.5, 3.0], Dir::Lower, None).0, Verdict::Ok);
        assert_eq!(judge(9.1, &[2.0, 2.5, 3.0], Dir::Lower, None).0, Verdict::Worse);
        assert_eq!(judge(9.0, &[2.0, 3.0], Dir::Lower, None).0, Verdict::Learning);
        // A metric that never moved: a 2 % floor, and 0 stays 0.
        assert_eq!(judge(60.0 * 0.99, &[60.0; 10], Dir::Higher, None).0, Verdict::Ok);
        assert_eq!(judge(1.0, &[0.0; 10], Dir::Lower, None).0, Verdict::Worse);
        assert_eq!(judge(0.0, &[0.0; 10], Dir::Lower, None).0, Verdict::Ok);
        // Both limits: leaving the range either way.
        assert_eq!(judge(-0.5, &[1.0, 2.0, 1.5, 1.2, 1.8, 1.1, 1.9, 1.4], Dir::Both, None).0, Verdict::Worse);
    }

    #[test]
    fn fail_blocks_only_when_it_always_passed() {
        let always: Vec<_> = (0..4).map(|_| vec![higher(10.0, "pass")]).collect();
        let b = seeded(&always);
        let r = check(&b, &results(vec![higher(10.0, "fail")]), &none, MAX_CONTENDED);
        assert_eq!(r.worse, vec!["a:light status"]);
        // Failed once in the baseline: a fail does not block (its value still
        // counts).
        let mut flaky = always.clone();
        flaky[1] = vec![higher(10.0, "fail")];
        let b = seeded(&flaky);
        assert_eq!(check(&b, &results(vec![higher(10.0, "fail")]), &none, MAX_CONTENDED).exit_code(), 0);
        // Too few baseline runs to know.
        let b = seeded(&always[..2]);
        assert_eq!(check(&b, &results(vec![higher(10.0, "fail")]), &none, MAX_CONTENDED).exit_code(), 0);
    }

    #[test]
    fn error_and_unfinished_runs_are_infra() {
        let b = seeded(&[vec![lower(1.0)], vec![lower(1.0)], vec![lower(1.0)]]);
        let r = check(&b, &results(vec![test("a", "spikes", "spikes", "error", None, json!({"max": 10.0}))]), &none, MAX_CONTENDED);
        assert_eq!(r.exit_code(), EXIT_INFRA);
        let mut res = results(vec![lower(1.0)]);
        res["state"] = json!("error");
        assert_eq!(check(&b, &res, &none, MAX_CONTENDED).exit_code(), EXIT_INFRA);
        assert!(accept(&mut Baseline::default(), &res, "x").is_err());
        // Worse wins over infra.
        let r = check(&b, &results(vec![lower(5.0), test("a", "other", "spikes", "error", None, json!({}))]), &none, MAX_CONTENDED);
        assert_eq!(r.exit_code(), EXIT_WORSE);
    }

    #[test]
    fn new_tests_pass_and_learn() {
        let mut b = seeded(&[vec![lower(1.0)]]);
        let r = results(vec![lower(1.0), higher(3.0, "fail")]);
        assert_eq!(check(&b, &r, &none, MAX_CONTENDED).exit_code(), 0);
        accept(&mut b, &r, "next").unwrap();
        assert_eq!(b.tests["a:light"].metrics["value"], vec![3.0]);
        assert_eq!(b.tests["a:light"].statuses, vec!["fail"]);
        // Accepting the same file again changes nothing.
        accept(&mut b, &r, "next").unwrap();
        assert_eq!(b.tests["a:light"].statuses.len(), 1);
    }

    #[test]
    fn window_rolls_and_errors_are_not_recorded() {
        let mut b = Baseline { window: 3, ..Baseline::default() };
        for i in 0..5 {
            accept(&mut b, &results(vec![lower(i as f64)]), &format!("r{i}")).unwrap();
        }
        assert_eq!(b.tests["a:spikes"].metrics["value"], vec![2.0, 3.0, 4.0]);
        accept(&mut b, &results(vec![test("a", "spikes", "spikes", "error", None, json!({"max": 1.0}))]), "e").unwrap();
        assert_eq!(b.tests["a:spikes"].statuses.len(), 3);
        assert_eq!(b.tests["a:spikes"].metrics["value"], vec![2.0, 3.0, 4.0]);
        b.window = 2;
        trim(&mut b);
        assert_eq!(b.tests["a:spikes"].metrics["value"], vec![3.0, 4.0]);
    }

    fn busy(t: (String, Value)) -> (String, Value) {
        let (s, mut t) = t;
        t["load"] = json!({"contended": true});
        (s, t)
    }

    #[test]
    fn contended_tests_are_not_judged_or_accepted() {
        let runs: Vec<_> = (0..4).map(|_| vec![lower(1.0), higher(10.0, "pass"), sanity(14.0, 0.4, "pass"), test("a", "x", "misses", "pass", Some(0.0), json!({"max": 0.0}))]).collect();
        let mut b = seeded(&runs);
        // One of four contended (not more than a quarter): judged without it.
        let r = results(vec![busy(lower(50.0)), higher(10.0, "pass"), sanity(14.0, 0.4, "pass"), test("a", "x", "misses", "pass", Some(0.0), json!({"max": 0.0}))]);
        let rep = check(&b, &r, &none, MAX_CONTENDED);
        assert_eq!(rep.exit_code(), 0);
        assert!(rep.lines[0].ends_with("contended, not judged"));
        accept(&mut b, &r, "busy1").unwrap();
        assert_eq!(b.tests["a:spikes"].metrics["value"].len(), 4);
        assert_eq!(b.tests["a:light"].metrics["value"].len(), 5);
        // Two of four: the machine was busy.
        let r = results(vec![busy(lower(50.0)), busy(higher(1.0, "fail")), sanity(14.0, 0.4, "pass"), test("a", "x", "misses", "pass", Some(0.0), json!({"max": 0.0}))]);
        let rep = check(&b, &r, &none, MAX_CONTENDED);
        assert_eq!(rep.exit_code(), EXIT_INFRA);
        assert!(rep.infra[0].starts_with("machine busy: 2 of 4"));
        // A real regression elsewhere still blocks.
        let r = results(vec![busy(lower(50.0)), busy(higher(1.0, "fail")), sanity(14.0, 3.0, "pass"), test("a", "x", "misses", "pass", Some(0.0), json!({"max": 0.0}))]);
        assert_eq!(check(&b, &r, &none, MAX_CONTENDED).exit_code(), EXIT_WORSE);
    }

    fn commits() -> Vec<Commit> {
        vec![
            Commit { sha: "aaaa1111bbbb2222cccc3333dddd4444eeee5555".into(), patch_id: Some("p1".into()) },
            Commit { sha: "ffff0000ffff0000ffff0000ffff0000ffff0000".into(), patch_id: None },
        ]
    }

    #[test]
    fn override_matching() {
        let mut no = |_: &str| None;
        assert_eq!(match_override("", &commits(), &mut no), None);
        assert_eq!(match_override("aaaa111 flaky light\n", &commits(), &mut no), Some(Override::Run("aaaa111".into())));
        assert_eq!(match_override("FFFF0000FFFF skip\n", &commits(), &mut no), Some(Override::Skip("ffff0000ffff".into())));
        // Too short, not hex, comments, other commits: ignored.
        assert_eq!(match_override("aaaa11\n# aaaa1111\nzzzz1111\n1234567\n", &commits(), &mut no), None);
        // The last matching line decides.
        assert_eq!(match_override("aaaa1111\naaaa1111 skip\n", &commits(), &mut no), Some(Override::Skip("aaaa1111".into())));
        assert_eq!(match_override("aaaa1111 skip\nffff0000ffff\n", &commits(), &mut no), Some(Override::Run("ffff0000ffff".into())));
        // The branch's commit before the rebase: same patch id.
        let mut pre = |s: &str| (s == "9999999").then(|| "p1".to_owned());
        assert_eq!(match_override("9999999 skip", &commits(), &mut pre), Some(Override::Skip("9999999".into())));
        let mut other = |_: &str| Some("p2".to_owned());
        assert_eq!(match_override("9999999", &commits(), &mut other), None);
    }
}
