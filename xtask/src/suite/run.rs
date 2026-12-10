//! One suite run: the chosen spots and tests in the running game (or a fresh
//! one), results in `$GAME_OUT/suite/<time>/` (results.json, progress.log,
//! frames per spot and test). Both files write `~` for the home folder, so
//! they hold no user name.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::{Value, json};

use super::checks::{self, Img};
use super::config::{Config, Spot, Test};
use super::game::{self, Game};
use super::load;
use super::rigs;

pub struct Options {
    pub spots: Option<Vec<String>>,
    pub tests: Option<Vec<String>>,
    pub all_tests: bool,
    pub launch: bool,
    pub stop: bool,
    pub baseline: bool,
    pub env: Vec<String>,
    pub out: Option<PathBuf>,
}

struct Run {
    game: Game,
    out: PathBuf,
    log: std::fs::File,
    results: Value,
    /// The grey change beyond which a pixel counts as moving: 3 sigma of the
    /// noise baseline.
    cut: f64,
    /// Other processes' CPU beyond which a test is contended.
    contended_cpu: f64,
}

/// `s` with `~` for the home folder `home`.
pub fn tilde_with(s: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() { s.to_owned() } else { s.replace(home, "~") }
}

/// `s` with `~` for `$HOME`.
pub fn tilde(s: &str) -> String {
    tilde_with(s, &std::env::var("HOME").unwrap_or_default())
}

/// Every string in `v` with `~` for `home`.
pub fn tilde_all(v: &mut Value, home: &str) {
    match v {
        Value::String(s) => *s = tilde_with(s, home),
        Value::Array(a) => a.iter_mut().for_each(|x| tilde_all(x, home)),
        Value::Object(o) => o.values_mut().for_each(|x| tilde_all(x, home)),
        _ => {}
    }
}

fn now() -> String {
    let o = std::process::Command::new("date").arg("+%H:%M:%S").output();
    o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default()
}

fn stamp(fmt: &str) -> String {
    let o = std::process::Command::new("date").arg(fmt).output();
    o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default()
}

/// The motion measure's capture (sanity checks and the noise baseline):
/// clips of consecutive frames, seconds apart.
const MOTION_CLIPS: usize = 3;
const MOTION_FRAMES: usize = 30;
const MOTION_GAP: f64 = 3.0;

fn read_clips(files: &[Vec<PathBuf>]) -> Result<Vec<Vec<Img>>> {
    files.iter().map(|c| c.iter().map(|f| Img::read(f)).collect()).collect()
}

/// The mean brightness (0-255) of a region over frames.
fn mean_luma(files: &[PathBuf], region: [f64; 4]) -> Result<f64> {
    let mut sum = 0.0;
    for f in files {
        let l = Img::load(f)?.luma_region(region);
        sum += l.iter().sum::<f64>() / l.len().max(1) as f64;
    }
    Ok(sum / files.len().max(1) as f64)
}

impl Run {
    fn say(&mut self, msg: impl AsRef<str>) {
        let line = tilde(&format!("{} {}", now(), msg.as_ref()));
        println!("{line}");
        let _ = writeln!(self.log, "{line}");
    }

    fn save(&self) {
        let tmp = self.out.join("results.json.tmp");
        let mut r = self.results.clone();
        tilde_all(&mut r, &std::env::var("HOME").unwrap_or_default());
        if std::fs::write(&tmp, serde_json::to_vec_pretty(&r).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, self.out.join("results.json"));
        }
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.out).unwrap_or(p).display().to_string()
    }

    fn test(&mut self, spot: &Spot, t: &Test, folder: &Path) -> Result<Value> {
        let d = folder.join(&t.id);
        std::fs::create_dir_all(&d)?;
        let g = &self.game;
        let mut r = json!({"frames": []});
        match t.kind.as_str() {
            "sanity" => {
                let f = d.join("frame.png");
                std::fs::copy(g.shot()?, &f)?;
                let img = checks::sanity(&Img::load(&f)?);
                let s = g.frame_summary();
                let mut bad = Vec::new();
                if img["ok"] != true {
                    bad.push(format!("picture mean {} spread {}", img["mean"], img["spread"]));
                }
                if s["gpu_errors"].as_f64().unwrap_or(0.0) > 0.0 {
                    bad.push(format!("gpu_errors {}", s["gpu_errors"]));
                }
                for k in ["refused", "dropped"] {
                    if s[k].as_array().is_some_and(|a| a.iter().any(|v| v.as_u64() != Some(0))) {
                        bad.push(format!("{k} {}", s[k]));
                    }
                }
                if let (Some(min), Some(fps)) = (t.min_fps, s["fps"].as_f64())
                    && fps < min
                {
                    bad.push(format!("fps {fps}"));
                }
                // How much of the picture moves beyond the noise: three
                // clips of 30 consecutive frames from the game's own
                // capture, 3 s apart, each pixel's own change.
                let clips = read_clips(&g.clips(&d.join("motion"), MOTION_CLIPS, MOTION_FRAMES, MOTION_GAP)?)?;
                let heat = d.join("motion.png");
                let motion = checks::motion(&clips, &heat, self.cut)?;
                let over = matches!((t.max_moving, motion["value"].as_f64()), (Some(max), Some(v)) if v > max);
                let moving = format!(
                    "moving {}%{} (noise {}, cut {})",
                    motion["value"],
                    t.max_moving.filter(|_| over).map(|m| format!(" over {m}%")).unwrap_or_default(),
                    motion["noise_sigma"],
                    motion["cut"]
                );
                let note = if bad.is_empty() && !over {
                    format!("fps {}, gpu {} ms, {moving}", s["fps"], s["gpu_ms"])
                } else {
                    bad.iter().cloned().chain([moving]).collect::<Vec<_>>().join("; ")
                };
                let failed = !bad.is_empty() || over;
                return Ok(json!({
                    "value": s["fps"], "status": if failed { "fail" } else { "pass" }, "note": note,
                    "picture": img, "summary": s, "motion": motion, "frames": [self.rel(&f), self.rel(&heat)],
                }));
            }
            "flicker" | "spikes" => {
                let n = t.frames.unwrap_or(if t.kind == "flicker" { 20 } else { 40 });
                let files = g.burst(&d, n, 0.1)?;
                let imgs = files.iter().map(|f| Img::load(f)).collect::<Result<Vec<_>>>()?;
                if t.kind == "flicker" {
                    r = checks::flicker(&imgs, t.region());
                    r["frames"] = json!([self.rel(&files[0])]);
                } else {
                    let heat = d.join("heat.png");
                    r = checks::spikes(&imgs, t.region(), &heat)?;
                    r["frames"] = json!([self.rel(&files[0]), self.rel(&heat)]);
                }
            }
            "region_stability" => {
                let every = t.every.unwrap_or(2.0);
                let n = (t.seconds.unwrap_or(60.0) / every).round().max(2.0) as usize;
                let files = g.burst(&d, n, every)?;
                let imgs = files.iter().map(|f| Img::load(f)).collect::<Result<Vec<_>>>()?;
                r = checks::region_stability(&imgs, t.region());
                let dev: Vec<f64> = r["deviations"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                let worst = dev.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i);
                r["frames"] = json!([self.rel(&files[0]), self.rel(&files[worst])]);
            }
            "vertical_bar" => {
                let files = g.burst(&d, 3, 0.3)?;
                let mut best: Option<(Value, usize)> = None;
                for (i, f) in files.iter().enumerate() {
                    let v = checks::vertical_bar(&Img::load(f)?, t.region(), &d.join(format!("bar{i}.png")))?;
                    if best.as_ref().is_none_or(|(b, _)| v["value"].as_u64() < b["value"].as_u64()) {
                        best = Some((v, i));
                    }
                }
                let (v, i) = best.unwrap_or((json!({}), 0));
                r = v;
                let mut frames = vec![self.rel(&files[i])];
                let mark = d.join(format!("bar{i}.png"));
                if mark.exists() {
                    frames.push(self.rel(&mark));
                }
                r["frames"] = json!(frames);
            }
            "light_switch" => {
                // Here: at the test's place, its camera, photo mode (steps
                // 1-2). 3: brightness. 4: out of photo mode. 5: the place and
                // camera again. 6: the switch. 7: the place and camera again.
                // 8: photo mode. 9: brightness. 10: the change.
                let mean = |files: &[PathBuf]| mean_luma(files, t.region());
                let before = g.burst(&d.join("before"), 5, 0.2)?;
                let b = mean(&before)?;
                g.leave_photo()?;
                g.place(spot, &mut |_| {})?;
                g.press(t.key.as_deref().unwrap_or("Triangle"), 0.4)?;
                std::thread::sleep(std::time::Duration::from_secs_f64(t.wait.unwrap_or(3.0)));
                g.place(spot, &mut |_| {})?;
                g.enter_photo()?;
                let after = g.burst(&d.join("after"), 5, 0.2)?;
                let a = mean(&after)?;
                r = json!({
                    "value": ((a - b).abs() * 10.0).round() / 10.0,
                    "before": (b * 10.0).round() / 10.0, "after": (a * 10.0).round() / 10.0,
                    "note": format!("brightness {b:.1} -> {a:.1}"),
                    "frames": [self.rel(&before[0]), self.rel(&after[0])],
                });
            }
            "close_up" => {
                // Here: the spot's camera, photo mode: brightness of `region`.
                // Then the closer camera (`near_cam`), photo mode: brightness
                // of `near_region`. Then back to the spot's camera, so the
                // next test finds the game where the run thinks it is.
                let Some(near_cam) = t.near_cam else { bail!("close_up needs near_cam") };
                let far = g.burst(&d.join("far"), 5, 0.2)?;
                let f = mean_luma(&far, t.region())?;
                let mut near_spot = spot.clone();
                near_spot.cam = near_cam;
                g.leave_photo()?;
                g.goto(&near_spot, &mut |_| {})?;
                let near = g.burst(&d.join("near"), 5, 0.2)?;
                let n = mean_luma(&near, t.near_region.unwrap_or([0.0, 0.0, 1.0, 1.0]))?;
                g.leave_photo()?;
                g.goto(spot, &mut |_| {})?;
                r = json!({
                    "value": ((f - n) * 10.0).round() / 10.0,
                    "far": (f * 10.0).round() / 10.0, "near": (n * 10.0).round() / 10.0,
                    "note": format!("brightness far {f:.1}, close {n:.1}"),
                    "frames": [self.rel(&far[0]), self.rel(&near[0])],
                });
            }
            "approach" => {
                // The test's camera, reached from each of `from_cams`: a
                // light that is on when the camera comes from one side and
                // off when it comes from the other. Out of photo mode, each
                // time: only the camera to `from`, 3 s, only the camera back,
                // `wait` s, brightness of `region`. The value is the largest
                // difference. Then the spot again, in photo mode.
                let Some(froms) = t.from_cams.clone().filter(|v| v.len() > 1) else {
                    bail!("approach needs two or more from_cams")
                };
                let wait = std::time::Duration::from_secs_f64(t.wait.unwrap_or(3.0));
                let (mut lumas, mut frames) = (Vec::new(), Vec::new());
                g.leave_photo()?;
                for (i, from) in froms.iter().enumerate() {
                    g.cam(from)?;
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    g.cam(&spot.cam)?;
                    std::thread::sleep(wait);
                    let shots = g.burst(&d.join(format!("from{i}")), 5, 0.2)?;
                    lumas.push(mean_luma(&shots, t.region())?);
                    frames.push(self.rel(&shots[0]));
                }
                g.goto(spot, &mut |_| {})?;
                let hi = lumas.iter().cloned().fold(f64::MIN, f64::max);
                let lo = lumas.iter().cloned().fold(f64::MAX, f64::min);
                let list = lumas.iter().map(|l| format!("{l:.1}")).collect::<Vec<_>>().join(", ");
                r = json!({
                    "value": ((hi - lo) * 10.0).round() / 10.0,
                    "brightness": lumas.iter().map(|l| (l * 10.0).round() / 10.0).collect::<Vec<_>>(),
                    "note": format!("brightness by approach: {list}"),
                    "frames": frames,
                });
            }
            "blue_cast" => {
                let f = d.join("frame.png");
                std::fs::copy(g.shot()?, &f)?;
                r = checks::blue_cast(&Img::load(&f)?, t.region());
                r["frames"] = json!([self.rel(&f)]);
            }
            "water_probe" => {
                let (lo, hi) = (t.min_height.unwrap_or(-2.0), t.max_height.unwrap_or(2.0));
                let mut rows = Vec::new();
                let mut bad = Vec::new();
                for [x, y, z] in t.points.clone().unwrap_or_default() {
                    let s = g.ask(&format!("water {x} {y} {z}"), "water at")?;
                    let l = s.lines().find(|l| l.starts_with("water at")).unwrap_or("");
                    let w: Vec<&str> = l.split_whitespace().collect();
                    let at = |k: &str| w.iter().position(|v| *v == k).and_then(|i| w.get(i + 1..i + 3));
                    match at("waves") {
                        Some([flag, h]) => {
                            let h: f64 = h.parse().unwrap_or(f64::NAN);
                            let ok = *flag == "1" && (lo..=hi).contains(&h);
                            rows.push(json!({"at": [x, y], "waves": *flag == "1", "height": h}));
                            if !ok {
                                bad.push(format!("{x},{y}: waves {flag} height {h:.2}"));
                            }
                        }
                        _ => bad.push(format!("{x},{y}: {l}")),
                    }
                }
                let note = if bad.is_empty() { format!("{} points with water", rows.len()) } else { bad.join("; ") };
                return Ok(json!({"value": bad.len(), "status": if bad.is_empty() { "pass" } else { "fail" }, "note": note, "points": rows, "frames": []}));
            }
            "misses" => {
                g.ask("misses reset", "regions")?;
                std::thread::sleep(std::time::Duration::from_secs(5));
                let s = g.ask("misses", "regions")?;
                let num = |key: &str| {
                    s.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
                };
                r = json!({
                    "value": num("missed pages "), "regions": num("regions with no block reached: "),
                    "report": s.lines().skip(1).take(12).collect::<Vec<_>>(), "frames": [],
                });
            }
            k => bail!("unknown test kind {k}"),
        }
        let v = r["value"].as_f64();
        r["status"] = json!(match (v, t.min, t.max) {
            (None, ..) => "error",
            (Some(_), None, None) => "info",
            (Some(v), lo, hi) => {
                if hi.is_some_and(|h| v > h) || lo.is_some_and(|l| v < l) { "fail" } else { "pass" }
            }
        });
        if r.get("note").is_none() {
            r["note"] = json!("");
        }
        Ok(r)
    }

    /// The noise baseline: three clips of 30 consecutive frames, 3 s apart, at the baseline place in
    /// photo mode; its noise sigma, and 3 sigma as the cut. Kept in
    /// `$GAME_OUT/suite/baseline/` (noise.json and the frames) for later runs.
    fn measure_baseline(&mut self, place: &Spot, dir: &Path) -> Result<Value> {
        self.say("noise baseline");
        let mut lines = Vec::new();
        let reached = self.game.goto(place, &mut |l| lines.push(l));
        for l in lines {
            self.say(l);
        }
        reached?;
        let tmp = dir.with_extension("new");
        let _ = std::fs::remove_dir_all(&tmp);
        let clips = read_clips(&self.game.clips(&tmp.join("frames"), MOTION_CLIPS, MOTION_FRAMES, MOTION_GAP)?)?;
        let sigma = checks::noise_sigma(&clips)?;
        let cut = 3.0 * sigma;
        let motion = checks::motion(&clips, &tmp.join("motion.png"), cut)?;
        let v = json!({
            "measured": stamp("+%Y-%m-%d %H:%M:%S"),
            "noise_sigma": checks::round(sigma, 3),
            "cut": checks::round(cut, 3),
            "moving": motion["value"],
            "place": place,
        });
        std::fs::write(tmp.join("noise.json"), serde_json::to_vec_pretty(&v)?)?;
        let _ = std::fs::remove_dir_all(dir);
        std::fs::rename(&tmp, dir)?;
        if let Err(e) = self.game.leave_photo() {
            self.say(format!("  could not leave photo mode: {e:#}"));
        }
        Ok(v)
    }

    fn spot(&mut self, spot: &Spot) {
        let idx = self.results["spots"].as_array().map_or(0, Vec::len);
        if let Some(a) = self.results["spots"].as_array_mut() {
            a.push(json!({"id": spot.id, "name": spot.name, "state": "running", "tests": []}));
        }
        self.save();
        self.say(format!("spot {}: {}", spot.id, spot.name));
        let folder = self.out.join(&spot.id);
        let tests: Vec<&Test> = spot.tests.iter().filter(|t| t.enabled).collect();
        // Go straight to where the first test runs (a test can have its own
        // place or time).
        let first = tests.first().map_or_else(|| spot.clone(), |t| t.place(spot));
        let mut lines = Vec::new();
        let reached = self.game.goto(&first, &mut |l| lines.push(l));
        for l in lines {
            self.say(l);
        }
        if let Err(e) = reached {
            self.say(format!("  FAIL getting there: {e:#}"));
            let s = &mut self.results["spots"][idx];
            s["state"] = json!("error");
            s["error"] = json!(format!("{e:#}"));
            for t in tests {
                if let Some(a) = s["tests"].as_array_mut() {
                    a.push(json!({"id": t.id, "name": t.title(), "kind": t.kind, "status": "error", "note": "spot not reached"}));
                }
            }
            self.save();
            let _ = self.game.leave_photo();
            return;
        }
        // Where the game is now: tests with their own place or time move it.
        let mut here = (first.tp, first.heading, first.time, first.cam);
        for t in tests {
            self.say(format!("  test {}", t.id));
            let place = t.place(spot);
            let want = (place.tp, place.heading, place.time, place.cam);
            let moved = if want == here {
                Ok(())
            } else {
                let mut lines = Vec::new();
                let _ = self.game.leave_photo();
                let r = self.game.goto(&place, &mut |l| lines.push(l));
                for l in lines {
                    self.say(l);
                }
                here = if r.is_ok() { want } else { ([f64::NAN; 3], 0.0, [99, 0], [f64::NAN; 7]) };
                r
            };
            // The machine's load right before the test and during it.
            let mut load = None;
            let mut r = match moved {
                Ok(()) => {
                    let own = std::process::id();
                    let before = load::sample(own);
                    let sampler = load::Sampler::start(own);
                    let r = self.test(&place, t, &folder);
                    load = Some(load::record(&before, &sampler.finish(), self.contended_cpu));
                    r
                }
                Err(e) => Err(e.context("getting to the test's place")),
            }.unwrap_or_else(|e| json!({"status": "error", "note": format!("{e:#}"), "frames": []}));
            r["id"] = json!(t.id);
            r["name"] = json!(t.title());
            r["kind"] = json!(t.kind);
            r["limits"] = json!({"min": t.min.or(t.min_fps), "max": t.max, "max_moving": t.max_moving});
            let short = load.as_ref().map(|l| format!(" [{}]", load::short(l))).unwrap_or_default();
            if let Some(l) = load {
                r["load"] = l;
            }
            self.say(format!("    {}: value {} {}{short}", r["status"].as_str().unwrap_or("?"), r["value"], r["note"].as_str().unwrap_or("")));
            if let Some(a) = self.results["spots"][idx]["tests"].as_array_mut() {
                a.push(r);
            }
            self.results["load"] = load::summary(&self.results);
            self.save();
        }
        self.results["spots"][idx]["state"] = json!("done");
        if let Err(e) = self.game.leave_photo() {
            self.say(format!("  could not leave photo mode: {e:#}"));
        }
        self.save();
    }
}

pub fn run(root: &Path, cfg: Config, o: Options) -> Result<()> {
    let spots = cfg.spots;
    let game = Game::new(root);
    let out = o.out.clone().unwrap_or_else(|| game.out.join("suite").join(stamp("+%Y%m%d-%H%M%S")));
    std::fs::create_dir_all(&out)?;
    // The suite page knows a run is still going by this pid, also for a run
    // started from the command line.
    std::fs::write(out.join("pid"), format!("{}\n", std::process::id()))?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(out.join("progress.log"))?;
    let spots: Vec<Spot> = spots
        .into_iter()
        .filter(|s| o.spots.as_ref().map_or(s.enabled, |w| w.contains(&s.id)))
        .map(|mut s| {
            if let Some(w) = &o.tests {
                for t in &mut s.tests {
                    t.enabled = w.contains(&format!("{}:{}", s.id, t.id));
                }
            } else if o.all_tests {
                for t in &mut s.tests {
                    t.enabled = true;
                }
            }
            s
        })
        .collect();
    std::fs::write(out.join("spots.json"), serde_json::to_vec_pretty(&spots)?)?;
    let mut run = Run {
        game,
        out,
        log,
        cut: f64::NAN,
        contended_cpu: load::contended_cpu(),
        results: json!({
            "started": stamp("+%Y-%m-%d %H:%M:%S"), "state": "running", "spots": [],
            "launch": o.launch, "env": o.env.join(" "),
        }),
    };
    // The machine, commit and suite version, for `suite share`.
    let (commit, dirty) = rigs::commit(root);
    run.results["machine"] = rigs::machine();
    run.results["commit"] = json!(commit);
    run.results["dirty"] = json!(dirty);
    run.results["suite_version"] = json!(rigs::suite_version(root));
    run.save();
    let res: Result<()> = (|| {
        if o.launch {
            let mut env = o.env.clone();
            if let Some(exe) = game::launch_exe(root, &o.env)? {
                run.say("game: the title ./macbox.sh remembered");
                env.push(format!("MACBOX_EXE={exe}"));
            }
            run.say(format!("launch {}", o.env.join(" ")));
            let l = run.game.script("launch.sh", &env)?;
            run.say(format!("  {}", l.lines().last().unwrap_or("")));
            let w = run.game.script("world.sh", &["900".into()])?;
            run.say(format!("  {}", w.lines().last().unwrap_or("")));
        } else if !run.game.running() {
            bail!("no game running (start one, or choose a fresh launch)");
        }
        run.results["run_dir"] = json!(run.game.run_dir()?.display().to_string());
        // The game picture's size on screen (points, without the title bar).
        if let Some([w, h]) = run.game.sh("picture_rect").ok().and_then(|r| {
            let v: Vec<u64> = r.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 4).then(|| [v[2], v[3]])
        }) {
            run.results["machine"]["window"] = json!(format!("{w}x{h}"));
        }
        run.save();
        // The FPS overlay out of every picture (back on at the end).
        match run.game.ask("hud off", "hud ") {
            Ok(_) => run.say("FPS overlay off"),
            Err(e) => run.say(format!("FPS overlay stays on: {e:#}")),
        }
        // The noise baseline: measured again when asked, or when there is
        // none yet; otherwise the last one.
        let dir = run.game.out.join("suite").join("baseline");
        let saved = std::fs::read(dir.join("noise.json")).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok());
        let base = match saved {
            Some(v) if !o.baseline && v["cut"].as_f64().is_some() => {
                run.say(format!("noise baseline from {}: sigma {}, cut {}", v["measured"].as_str().unwrap_or("?"), v["noise_sigma"], v["cut"]));
                v
            }
            _ => {
                let v = run.measure_baseline(&cfg.baseline.spot(), &dir)?;
                run.say(format!("  noise sigma {}, cut {}, moving {}%", v["noise_sigma"], v["cut"], v["moving"]));
                v
            }
        };
        run.cut = base["cut"].as_f64().unwrap_or(f64::NAN);
        run.results["baseline"] = base;
        run.save();
        for s in &spots {
            run.spot(s);
        }
        Ok(())
    })();
    match res {
        Ok(()) => run.results["state"] = json!("done"),
        Err(e) => {
            run.say(format!("FAIL: {e:#}"));
            run.results["state"] = json!("error");
            run.results["error"] = json!(format!("{e:#}"));
        }
    }
    if run.game.running() && run.game.ask("hud on", "hud ").is_ok() {
        run.say("FPS overlay on");
    }
    if o.stop {
        let _ = run.game.script("stop.sh", &[]);
    }
    run.results["finished"] = json!(stamp("+%Y-%m-%d %H:%M:%S"));
    run.save();
    let l = &run.results["load"];
    if !l.is_null() {
        let f = |v: &Value| v.as_f64().map_or("?".into(), |x| format!("{x}"));
        let line = format!(
            "load: others avg {}% peak {}%, load1 peak {}, memory free min {}%, gpu peak {}%, contended {} of {} tests",
            f(&l["others_avg"]),
            f(&l["others_peak"]),
            f(&l["load1_peak"]),
            f(&l["mem_free_min"]),
            f(&l["gpu_peak"]),
            l["contended"].as_array().map_or(0, Vec::len),
            l["tests"]
        );
        run.say(line);
    }
    run.say("end");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_becomes_tilde() {
        let home = "/Users/someone";
        assert_eq!(tilde_with("/Users/someone/Library/Caches/x", home), "~/Library/Caches/x");
        assert_eq!(tilde_with("/Users/someone/Library", "/Users/someone/"), "~/Library");
        assert_eq!(tilde_with("/tmp/x", home), "/tmp/x");
        assert_eq!(tilde_with("/tmp/x", ""), "/tmp/x");
        let mut r = json!({"run_dir": "/Users/someone/run", "spots": [{"tests": [{"note": "read /Users/someone/a.png"}]}], "n": 3});
        tilde_all(&mut r, home);
        assert_eq!(r, json!({"run_dir": "~/run", "spots": [{"tests": [{"note": "read ~/a.png"}]}], "n": 3}));
    }
}
