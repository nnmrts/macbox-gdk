//! Machine load around each test, so runs are comparable: one sample right
//! before the test, and samples every 1.5 s while it runs (averaged, and
//! the peak kept). A test is contended when other processes used more CPU
//! on average during it than `MACBOX_SUITE_CONTENDED_CPU` (percent of one
//! core, default 200). "Other" leaves out the game, Wine's helpers, the
//! window server (the game drives it) and the suite's own processes.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

/// Other processes' CPU (percent of one core) beyond which a test is
/// contended. An idle desktop with a terminal, a browser and the usual
/// daemons sums to about 100 %.
pub const CONTENDED_CPU: f64 = 200.0;
const GAP: Duration = Duration::from_millis(1500);

pub fn contended_cpu() -> f64 {
    std::env::var("MACBOX_SUITE_CONTENDED_CPU").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(CONTENDED_CPU)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    /// The 1-minute load average.
    pub load1: Option<f64>,
    /// CPU of all processes, percent of one core (ps's decaying average).
    pub cpu_total: f64,
    pub cpu_game: f64,
    pub cpu_others: f64,
    /// Other processes by CPU, the busiest first (at most 3).
    pub top: Vec<(String, f64)>,
    /// System-wide free memory, percent.
    pub mem_free: Option<f64>,
    /// GPU device utilisation, percent.
    pub gpu: Option<f64>,
}

/// A number as the C locale or a comma locale prints it.
fn num(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse().ok()
}

fn cmd(prog: &str, args: &[&str]) -> String {
    Command::new(prog)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// `sysctl -n vm.loadavg`: "{ 1.23 1.10 0.98 }".
pub fn parse_loadavg(s: &str) -> Option<f64> {
    s.split_whitespace().find(|w| *w != "{").and_then(num)
}

/// `memory_pressure -Q`: "System-wide memory free percentage: 29%".
pub fn parse_mem_free(s: &str) -> Option<f64> {
    s.lines().find_map(|l| l.split_once("free percentage:")).and_then(|(_, v)| num(v.trim().trim_end_matches('%')))
}

/// `ioreg -r -d 1 -c IOAccelerator`: the highest "Device Utilization %".
pub fn parse_gpu(s: &str) -> Option<f64> {
    let key = "\"Device Utilization %\"=";
    s.match_indices(key)
        .filter_map(|(i, _)| {
            let rest = &s[i + key.len()..];
            num(&rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())])
        })
        .reduce(f64::max)
}

/// `ps -A -o pid=,ppid=,pcpu=,comm=` into the CPU split. `own` is the suite's
/// process: it and everything below it count as neither game nor others.
pub fn parse_ps(s: &str, own: u32) -> Sample {
    let rows: Vec<(u32, u32, f64, &str)> = s
        .lines()
        .filter_map(|l| {
            // pid, ppid, cpu, then the command: the rest of the line (paths
            // can have spaces).
            fn field(s: &str) -> Option<(&str, &str)> {
                s.trim_start().split_once(char::is_whitespace)
            }
            let (pid, rest) = field(l)?;
            let (ppid, rest) = field(rest)?;
            let (cpu, comm) = field(rest)?;
            Some((pid.parse().ok()?, ppid.parse().ok()?, num(cpu)?, comm.trim()))
        })
        .collect();
    // The suite's own tree.
    let mut ours = vec![own];
    let mut grew = true;
    while grew {
        grew = false;
        for &(pid, ppid, ..) in &rows {
            if ours.contains(&ppid) && !ours.contains(&pid) {
                ours.push(pid);
                grew = true;
            }
        }
    }
    let mut x = Sample::default();
    let mut others: BTreeMap<String, f64> = BTreeMap::new();
    for &(pid, _, cpu, comm) in &rows {
        x.cpu_total += cpu;
        let name = comm.rsplit('/').next().unwrap_or(comm);
        let excluded = ours.contains(&pid) || comm.contains("wine") || name.ends_with(".exe") || name == "WindowServer";
        if comm.contains("gdk-run.exe") {
            x.cpu_game += cpu;
        } else if !excluded {
            x.cpu_others += cpu;
            *others.entry(name.to_owned()).or_default() += cpu;
        }
    }
    x.top = top3(others);
    x
}

fn top3(m: BTreeMap<String, f64>) -> Vec<(String, f64)> {
    let mut v: Vec<(String, f64)> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(3);
    v
}

pub fn sample(own: u32) -> Sample {
    let mut x = parse_ps(&cmd("ps", &["-A", "-o", "pid=,ppid=,pcpu=,comm="]), own);
    x.load1 = parse_loadavg(&cmd("sysctl", &["-n", "vm.loadavg"]));
    x.mem_free = parse_mem_free(&cmd("memory_pressure", &["-Q"]));
    x.gpu = parse_gpu(&cmd("ioreg", &["-r", "-d", "1", "-c", "IOAccelerator"]));
    x
}

fn mean(v: impl Iterator<Item = f64>) -> Option<f64> {
    let (s, n) = v.fold((0.0, 0usize), |(s, n), x| (s + x, n + 1));
    (n > 0).then(|| s / n as f64)
}

/// The samples' average (top: each name's average over all samples).
pub fn average(s: &[Sample]) -> Sample {
    let n = s.len().max(1) as f64;
    let mut names: BTreeMap<String, f64> = BTreeMap::new();
    for x in s {
        for (k, v) in &x.top {
            *names.entry(k.clone()).or_default() += v / n;
        }
    }
    Sample {
        load1: mean(s.iter().filter_map(|x| x.load1)),
        cpu_total: mean(s.iter().map(|x| x.cpu_total)).unwrap_or(0.0),
        cpu_game: mean(s.iter().map(|x| x.cpu_game)).unwrap_or(0.0),
        cpu_others: mean(s.iter().map(|x| x.cpu_others)).unwrap_or(0.0),
        top: top3(names),
        mem_free: mean(s.iter().filter_map(|x| x.mem_free)),
        gpu: mean(s.iter().filter_map(|x| x.gpu)),
    }
}

/// The worst of each field: the highest load and CPU, the least free
/// memory; top from the sample where others used the most.
pub fn peak(s: &[Sample]) -> Sample {
    let max = |f: &dyn Fn(&Sample) -> Option<f64>| s.iter().filter_map(f).reduce(f64::max);
    Sample {
        load1: max(&|x| x.load1),
        cpu_total: max(&|x| Some(x.cpu_total)).unwrap_or(0.0),
        cpu_game: max(&|x| Some(x.cpu_game)).unwrap_or(0.0),
        cpu_others: max(&|x| Some(x.cpu_others)).unwrap_or(0.0),
        top: s.iter().max_by(|a, b| a.cpu_others.total_cmp(&b.cpu_others)).map(|x| x.top.clone()).unwrap_or_default(),
        mem_free: s.iter().filter_map(|x| x.mem_free).reduce(f64::min),
        gpu: max(&|x| x.gpu),
    }
}

/// Contended: others used more than `limit` on average during the test.
pub fn contended(during: &[Sample], limit: f64) -> bool {
    !during.is_empty() && average(during).cpu_others > limit
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

pub fn to_json(x: &Sample) -> Value {
    json!({
        "load1": x.load1.map(r1), "cpu_total": r1(x.cpu_total), "cpu_game": r1(x.cpu_game),
        "cpu_others": r1(x.cpu_others),
        "top": x.top.iter().map(|(k, v)| json!([k, r1(*v)])).collect::<Vec<_>>(),
        "mem_free": x.mem_free.map(r1), "gpu": x.gpu.map(r1),
    })
}

/// A test's `load` in results.json.
pub fn record(before: &Sample, during: &[Sample], limit: f64) -> Value {
    json!({
        "before": to_json(before),
        "during": {"avg": to_json(&average(during)), "peak": to_json(&peak(during)), "samples": during.len()},
        "contended": contended(during, limit),
        "contended_cpu": limit,
    })
}

/// The progress line's field: "load before 3.1 / during 4.2 (others 35%)".
pub fn short(load: &Value) -> String {
    let f = |v: &Value| v.as_f64().map_or("?".into(), |x| format!("{x}"));
    let avg = &load["during"]["avg"];
    let mut s = format!("load before {} / during {} (others {}%", f(&load["before"]["load1"]), f(&avg["load1"]), f(&avg["cpu_others"]));
    if load["contended"] == true {
        let top: Vec<String> = avg["top"].as_array().into_iter().flatten().map(|t| format!("{} {}%", t[0].as_str().unwrap_or("?"), f(&t[1]))).collect();
        s.push_str(&format!(", CONTENDED: {}", top.join(", ")));
    }
    s.push(')');
    s
}

/// The run's summary from its tests' loads.
pub fn summary(results: &Value) -> Value {
    let mut tests = 0;
    let mut contended = Vec::new();
    let (mut others_max, mut load_max, mut gpu_max) = (None::<f64>, None::<f64>, None::<f64>);
    let mut mem_min = None::<f64>;
    let mut others_avg = Vec::new();
    let mx = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    for s in results["spots"].as_array().into_iter().flatten() {
        for t in s["tests"].as_array().into_iter().flatten() {
            let l = &t["load"];
            if l.is_null() {
                continue;
            }
            tests += 1;
            if l["contended"] == true {
                contended.push(format!("{}:{}", s["id"].as_str().unwrap_or("?"), t["id"].as_str().unwrap_or("?")));
            }
            let (avg, pk) = (&l["during"]["avg"], &l["during"]["peak"]);
            others_avg.extend(avg["cpu_others"].as_f64());
            others_max = mx(others_max, pk["cpu_others"].as_f64());
            load_max = mx(load_max, pk["load1"].as_f64());
            gpu_max = mx(gpu_max, pk["gpu"].as_f64());
            mem_min = match (mem_min, pk["mem_free"].as_f64()) {
                (Some(a), Some(b)) => Some(f64::min(a, b)),
                (a, b) => a.or(b),
            };
        }
    }
    json!({
        "tests": tests, "contended": contended,
        "others_avg": mean(others_avg.into_iter()).map(r1), "others_peak": others_max.map(r1),
        "load1_peak": load_max.map(r1), "mem_free_min": mem_min.map(r1), "gpu_peak": gpu_max.map(r1),
    })
}

/// Samples in a thread of its own until `finish`.
pub struct Sampler {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Vec<Sample>>,
}

impl Sampler {
    pub fn start(own: u32) -> Sampler {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut v = Vec::new();
            loop {
                v.push(sample(own));
                let mut waited = Duration::ZERO;
                while waited < GAP && !s.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                    waited += Duration::from_millis(100);
                }
                if s.load(Ordering::Relaxed) {
                    return v;
                }
            }
        });
        Sampler { stop, handle }
    }

    pub fn finish(self) -> Vec<Sample> {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.join().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(others: f64) -> Sample {
        Sample { cpu_others: others, cpu_total: others + 300.0, cpu_game: 300.0, ..Sample::default() }
    }

    #[test]
    fn contended_uses_the_average_during() {
        assert!(!contended(&[s(50.0), s(80.0), s(120.0)], 100.0));
        assert!(contended(&[s(90.0), s(150.0), s(120.0)], 100.0));
        // One busy moment does not make a test contended.
        assert!(!contended(&[s(10.0), s(10.0), s(10.0), s(250.0)], 100.0));
        assert!(!contended(&[], 100.0));
        let r = record(&s(500.0), &[s(20.0), s(30.0)], 100.0);
        assert_eq!(r["contended"], false);
        assert_eq!(r["during"]["avg"]["cpu_others"], 25.0);
        assert_eq!(r["during"]["peak"]["cpu_others"], 30.0);
        assert_eq!(r["before"]["cpu_others"], 500.0);
    }

    #[test]
    fn ps_split() {
        let ps = "\
    1     0   1,5 /sbin/launchd
  100     1 325,1 /Users/x/target/release/gdk-run.exe
  101     1  40.0 /System/Library/SkyLight.framework/Resources/WindowServer
  102     1   9.0 /opt/wine/bin/wineserver
  200     1   5.0 /usr/bin/cargo
  201   200  95.0 /Users/x/target/debug/xtask
  202   201  30.0 /usr/sbin/screencapture
  300     1  60.0 /Applications/Some Browser.app/Contents/MacOS/Some Browser
  301     1  20.0 /Applications/Some Browser.app/Contents/MacOS/Some Browser
  400     1   2.0 /usr/libexec/trustd
";
        let x = parse_ps(ps, 201);
        assert_eq!(x.cpu_game, 325.1);
        assert_eq!(x.cpu_others, 1.5 + 5.0 + 80.0 + 2.0);
        assert_eq!(x.top[0], ("Some Browser".to_owned(), 80.0));
        assert_eq!(x.top.len(), 3);
        assert!((x.cpu_total - 587.6).abs() < 1e-9);
    }

    #[test]
    fn small_parsers() {
        assert_eq!(parse_loadavg("{ 3,25 2.00 1.00 }"), Some(3.25));
        assert_eq!(parse_mem_free("The system has ...\nSystem-wide memory free percentage: 29%\n"), Some(29.0));
        assert_eq!(parse_gpu("| \"PerformanceStatistics\" = {\"Device Utilization %\"=89,\"Renderer Utilization %\"=80}"), Some(89.0));
        assert_eq!(parse_gpu("nothing"), None);
    }

    #[test]
    fn summary_counts_contended() {
        let t = |id: &str, c: bool| json!({"id": id, "load": record(&s(0.0), &[s(if c { 300.0 } else { 10.0 })], 200.0)});
        let r = json!({"spots": [{"id": "a", "tests": [t("x", false), t("y", true)]}]});
        let m = summary(&r);
        assert_eq!(m["tests"], 2);
        assert_eq!(m["contended"], json!(["a:y"]));
        assert_eq!(m["others_peak"], 300.0);
    }
}
