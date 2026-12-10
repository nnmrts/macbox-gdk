//! Driving the running game for the suite: the trainer command channel, the
//! live keys file, in-game screenshots and screen captures, and the
//! scripts in `tools/macos/game` (launch, world, photo, `lib.sh` helpers).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};

use super::checks::Img;
use super::config::Spot;

pub struct Game {
    pub dir: PathBuf,
    pub out: PathBuf,
}

/// `$GAME_OUT`, as `lib.sh` has it.
pub fn game_out() -> PathBuf {
    std::env::var_os("GAME_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Caches/macbox-gdk/game"))
}

fn secs(s: f64) {
    sleep(Duration::from_secs_f64(s));
}

/// The title a fresh launch should start, when `run.sh` would not find one
/// on its own: `MACBOX_EXE` from `--env`, the environment or the repo-root
/// `.env` wins (`None`: nothing to add); otherwise the title `./macbox.sh`
/// remembered. An error when there is none.
pub fn launch_exe(root: &Path, passed: &[String]) -> Result<Option<String>> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    pick_exe(
        passed,
        std::env::var("MACBOX_EXE").ok().as_deref(),
        std::fs::read_to_string(root.join(".env")).ok().as_deref(),
        std::fs::read_to_string(home.join(".config/macbox-gdk/last-title.txt")).ok().as_deref(),
        |p| Path::new(p).is_file(),
    )
}

fn pick_exe(
    passed: &[String],
    env: Option<&str>,
    dotenv: Option<&str>,
    last_title: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Result<Option<String>> {
    let set = |v: &str| !v.trim().is_empty();
    if passed.iter().any(|a| a.strip_prefix("MACBOX_EXE=").is_some_and(set)) || env.is_some_and(set) {
        return Ok(None);
    }
    // run.sh's reading of .env: `[export ]KEY=value`, value maybe quoted.
    let from_dotenv = dotenv.unwrap_or_default().lines().any(|l| {
        let l = l.trim();
        let l = l.strip_prefix("export ").unwrap_or(l);
        l.split_once('=').is_some_and(|(k, v)| k.trim() == "MACBOX_EXE" && set(v.trim_matches(['"', '\''])))
    });
    if from_dotenv {
        return Ok(None);
    }
    match last_title.map(str::trim) {
        Some(p) if !p.is_empty() && exists(p) => Ok(Some(p.to_owned())),
        _ => bail!(
            "no game set: set MACBOX_EXE=/path/to/the/title.exe in the environment or in .env at the repo root, or start the title once with ./macbox.sh"
        ),
    }
}

impl Game {
    pub fn new(root: &Path) -> Game {
        Game { dir: root.join("tools/macos/game"), out: game_out() }
    }

    pub fn running(&self) -> bool {
        Command::new("pgrep").args(["-f", "gdk-run[.]exe"]).output().is_ok_and(|o| o.status.success())
    }

    pub fn run_dir(&self) -> Result<PathBuf> {
        let c = std::fs::read_to_string(self.out.join("current")).context("no game run yet")?;
        Ok(PathBuf::from(c.trim()))
    }

    /// Shell with `lib.sh` sourced; its stdout, or its last error line.
    pub fn sh(&self, snippet: &str) -> Result<String> {
        let lib = self.dir.join("lib.sh");
        let o = Command::new("sh")
            .args(["-c", &format!(". \"{}\"; {snippet}", lib.display())])
            .arg(self.dir.join("x"))
            .output()
            .context("running sh")?;
        let text = String::from_utf8_lossy(&o.stdout).trim().to_owned();
        if !o.status.success() {
            let err = String::from_utf8_lossy(&o.stderr);
            // The script's own `FAIL:` line (lib.sh `die`) over any log tail.
            let lines = || err.lines().chain(text.lines()).filter(|l| !l.trim().is_empty());
            let last = lines().rfind(|l| l.starts_with("FAIL:")).or_else(|| lines().next_back()).unwrap_or("failed").to_owned();
            bail!("{last}");
        }
        Ok(text)
    }

    /// `tools/macos/game/<name>`; its stdout, or its last error line.
    pub fn script(&self, name: &str, args: &[String]) -> Result<String> {
        let o = Command::new("sh").arg(self.dir.join(name)).args(args).output().context("running sh")?;
        let text = String::from_utf8_lossy(&o.stdout).trim().to_owned();
        if !o.status.success() {
            let err = String::from_utf8_lossy(&o.stderr);
            let last = err.lines().chain(text.lines()).rfind(|l| !l.trim().is_empty()).unwrap_or("failed").to_owned();
            bail!("{name}: {last}");
        }
        Ok(text)
    }

    /// Trainer commands; the replies once one line satisfies `done`.
    pub fn cmd(&self, lines: &str, done: impl Fn(&str) -> bool, timeout: f64) -> Result<String> {
        self.cmd_until(lines, |s| s.lines().any(&done), timeout)
    }

    /// Like [`Self::cmd`], done when `done` holds for the whole reply.
    pub fn cmd_until(&self, lines: &str, done: impl Fn(&str) -> bool, timeout: f64) -> Result<String> {
        let f = self.run_dir()?.join("frames");
        std::fs::write(f.join("cmd.out"), "")?;
        std::fs::write(f.join("cmd"), format!("{}\n", lines.trim_end()))?;
        let t = Instant::now();
        while t.elapsed().as_secs_f64() < timeout {
            let s = std::fs::read_to_string(f.join("cmd.out")).unwrap_or_default();
            if done(&s) {
                secs(0.1);
                return Ok(std::fs::read_to_string(f.join("cmd.out")).unwrap_or(s));
            }
            secs(0.05);
        }
        bail!("no reply to `{}` in {timeout:.0} s", lines.lines().next().unwrap_or(""))
    }

    /// A trainer command whose reply starts with `prefix` (or is an error).
    pub fn ask(&self, lines: &str, prefix: &str) -> Result<String> {
        let s = self.cmd(lines, |l| l.starts_with(prefix) || l.starts_with("error"), 6.0)?;
        if let Some(e) = s.lines().find(|l| l.starts_with("error")) {
            bail!("`{}`: {e}", lines.lines().next().unwrap_or(""));
        }
        Ok(s)
    }

    pub fn press(&self, key: &str, hold: f64) -> Result<()> {
        let k = self.run_dir()?.join("keys");
        std::fs::write(&k, format!("{key}\n"))?;
        secs(hold);
        std::fs::write(&k, "")?;
        Ok(())
    }

    /// A new in-game screenshot (half the backbuffer).
    pub fn shot(&self) -> Result<PathBuf> {
        Ok(PathBuf::from(self.sh("game_shot")?))
    }

    /// `count` frames from the game's own capture, copied to `folder` as
    /// NN.png: consecutive frames when `gap` is under 0.6 s, otherwise `gap`
    /// seconds apart. Independent of what covers the window.
    pub fn burst(&self, folder: &Path, count: usize, gap: f64) -> Result<Vec<PathBuf>> {
        std::fs::create_dir_all(folder)?;
        // Short gaps: consecutive frames, every present (one clip). Long
        // gaps: one requested frame at a time (each takes about 0.5 s).
        if gap < 0.6 {
            let tmp = folder.join("clip");
            let all = self.clip(&tmp, count)?;
            let mut files = Vec::new();
            for (i, p) in all.iter().enumerate() {
                let f = folder.join(format!("{i:02}.png"));
                std::fs::rename(p, &f)?;
                files.push(f);
            }
            let _ = std::fs::remove_dir_all(&tmp);
            return Ok(files);
        }
        let frames = self.run_dir()?.join("frames");
        let mut last = newest_frame(&frames).0;
        let mut files = Vec::new();
        for i in 0..count {
            let t = Instant::now();
            std::fs::write(frames.join("clip"), "1")?;
            let got = loop {
                let (n, p) = newest_frame(&frames);
                if n > last {
                    break p;
                }
                ensure!(t.elapsed().as_secs_f64() < 10.0, "burst: no frame {i} from the game's capture in 10 s");
                secs(0.01);
            };
            last = newest_frame(&frames).0;
            // Let the file be written out.
            secs(0.05);
            let f = folder.join(format!("{i:02}.png"));
            std::fs::copy(got.ok_or_else(|| anyhow::anyhow!("burst: frame {i} vanished"))?, &f)?;
            files.push(f);
            let spent = t.elapsed().as_secs_f64();
            if i + 1 < count && spent < gap {
                secs(gap - spent);
            }
        }
        Ok(files)
    }

    /// `count` consecutive frames as the game presents them (its own
    /// capture, `<frames>/clip`: independent of what covers the window),
    /// copied to `folder` as NN.png.
    pub fn clip(&self, folder: &Path, count: usize) -> Result<Vec<PathBuf>> {
        std::fs::create_dir_all(folder)?;
        let frames = self.run_dir()?.join("frames");
        let number = |p: &Path| -> Option<u64> {
            let n = p.file_name()?.to_str()?;
            n.strip_prefix("frame-")?.strip_suffix(".png")?.parse().ok()
        };
        let saved = || -> Vec<(u64, PathBuf)> {
            let mut v: Vec<_> = std::fs::read_dir(&frames)
                .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).filter_map(|p| number(&p).map(|n| (n, p))).collect())
                .unwrap_or_default();
            v.sort();
            v
        };
        let last = saved().last().map_or(0, |(n, _)| *n);
        std::fs::write(frames.join("clip"), count.to_string())?;
        let t = Instant::now();
        let mut new = Vec::new();
        while t.elapsed().as_secs_f64() < 30.0 + count as f64 {
            new = saved().into_iter().filter(|(n, _)| *n > last).collect();
            if new.len() >= count {
                break;
            }
            secs(0.2);
        }
        ensure!(new.len() >= count, "clip: {} of {count} frames saved", new.len());
        secs(0.5);
        let mut files = Vec::new();
        for (i, (_, p)) in new.iter().take(count).enumerate() {
            let f = folder.join(format!("{i:02}.png"));
            std::fs::copy(p, &f)?;
            files.push(f);
        }
        Ok(files)
    }

    /// `count` clips of `frames` consecutive frames, `gap` s apart, in
    /// `folder/0`, `folder/1`, ...
    pub fn clips(&self, folder: &Path, count: usize, frames: usize, gap: f64) -> Result<Vec<Vec<PathBuf>>> {
        let mut out = Vec::new();
        for k in 0..count {
            if k > 0 {
                secs(gap);
            }
            out.push(self.clip(&folder.join(k.to_string()), frames)?);
        }
        Ok(out)
    }

    pub fn pos(&self) -> Result<[f64; 3]> {
        let s = self.ask("pos", "pos ")?;
        let l = s.lines().find(|l| l.starts_with("pos ")).ok_or_else(|| anyhow!("pos: {s}"))?;
        let v: Vec<f64> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        ensure!(v.len() >= 3, "pos: {l}");
        Ok([v[0], v[1], v[2]])
    }

    /// The renderer log's last frame summary: fps, gpu_ms, gpu_errors,
    /// refused, dropped.
    pub fn frame_summary(&self) -> serde_json::Value {
        let log = self.run_dir().ok().and_then(|d| std::fs::read(d.join("renderer.log")).ok()).unwrap_or_default();
        let log = String::from_utf8_lossy(&log);
        let Some(line) = log.lines().rev().find(|l| l.contains("metal frame summary")) else {
            return serde_json::json!({});
        };
        let line: String = strip_ansi(line);
        let field = |k: &str| -> Option<&str> {
            let at = line.find(&format!(" {k}="))? + k.len() + 2;
            let rest = &line[at..];
            if rest.starts_with('[') {
                rest.find(']').map(|e| &rest[..=e])
            } else {
                rest.split_whitespace().next()
            }
        };
        let num = |k: &str| field(k).and_then(|v| v.parse::<f64>().ok());
        let list = |k: &str| -> Vec<u64> {
            field(k).map(|v| v.trim_matches(['[', ']']).split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default()
        };
        serde_json::json!({
            "fps": num("fps"), "gpu_ms": num("gpu_ms"), "gpu_errors": num("gpu_errors"),
            "refused": list("refused"), "dropped": list("dropped"),
        })
    }

    /// The game's state, from the trainer (measured 2026-12-09 in each):
    ///
    /// | state     | game timer | cinematic cam | gameplay cam |
    /// |-----------|------------|---------------|--------------|
    /// | gameplay  | runs       | 0             | 1            |
    /// | idle      | runs       | 1             | 0            |
    /// | scripted  | runs       | 0             | 0            |
    /// | pause     | stopped    | 0             | 1            |
    /// | photo-ui  | stopped    | 0             | 0            |
    /// | photo     | stopped    | 0             | 0            |
    ///
    /// `scripted`: gameplay with our fixed camera on. Photo mode with its UI
    /// (`photo-ui`) or hidden (`photo`): its button hints on screen or not.
    /// With our camera on, the pause menu reads 0 too: its panel on screen
    /// tells it apart.
    pub fn state(&self) -> Result<&'static str> {
        // Read from the game, not the picture. Two unnamed natives found by
        // calling every argument-free yes/no native in each state, each state
        // checked on screen before and after (2026-12-09, 12 samples):
        //   0x720E1FEEB8C2F549: 1 in the pause menu and in photo mode
        //   0xF43518F1377A2AB1: 1 in photo mode only (UI shown or hidden)
        // None tells photo mode's UI shown from hidden: that one stays visual.
        // Do not probe natives blindly in the pause menu: _CLOSE_ALL_UIAPPS
        // (0xDCF3A5ED52848F08) closes it.
        let q = "ncall 0x720E1FEEB8C2F549\nncall 0xF43518F1377A2AB1\nncall 0xCE552407408387F8\nncall 0xB7CB1BED799F158E";
        let four = |s: &str| s.lines().filter(|l| l.starts_with("ret") || l.starts_with("error")).count() >= 4;
        let s = self.cmd_until(q, four, 6.0)?;
        ensure!(!s.lines().any(|l| l.starts_with("error")), "state: {}", s.trim());
        let r: Vec<bool> = s
            .lines()
            .filter(|l| l.starts_with("ret"))
            .filter_map(|l| l.split_whitespace().nth(1).and_then(|v| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok()))
            .map(|v| v & 1 == 1)
            .collect();
        ensure!(r.len() == 4, "state: unexpected replies: {}", s.trim());
        let (menu, photo, cine, gameplay) = (r[0], r[1], r[2], r[3]);
        if !menu {
            return Ok(if cine { "idle" } else if gameplay { "gameplay" } else { "scripted" });
        }
        if !photo {
            return Ok("pause");
        }
        let img = Img::read(&self.shot()?)?;
        let count = |b: [usize; 4], test: &dyn Fn(f64) -> bool| -> usize {
            let (x0, y0, x1, y1) = (b[0] * img.w / 1280, b[1] * img.h / 720, b[2] * img.w / 1280, b[3] * img.h / 720);
            let mut n = 0;
            for y in y0..y1 {
                for x in x0..x1 {
                    if test(img.luma(y * img.w + x)) {
                        n += 1;
                    }
                }
            }
            n * 1280 * 720 / (img.w * img.h).max(1)
        };
        // Photo mode's button hints down the right edge: about 1800 bright
        // pixels shown, 0 hidden (a bright sky there: a few hundred).
        Ok(if count([1020, 440, 1270, 670], &|l| l >= 236.0) >= 500 { "photo-ui" } else { "photo" })
    }

    /// Into photo mode with its UI hidden: Options opens the pause menu, Square its
    /// photo mode, Triangle hides the UI. Each step by [`Self::state`].
    pub fn enter_photo(&self) -> Result<()> {
        let mut last = "";
        for _ in 0..12 {
            last = self.state()?;
            match last {
                "photo" => return Ok(()),
                "photo-ui" => self.press("Triangle", 0.4)?,
                "pause" => self.press("Square", 0.4)?,
                _ => self.press("Options", 0.4)?,
            }
            secs(2.0);
        }
        bail!("could not get into photo mode (state: {last})")
    }

    /// Back to gameplay: Circle shows a hidden photo-mode UI, Circle again leaves
    /// photo mode for the pause menu, Options closes that, and our camera goes
    /// off. Each step by [`Self::state`].
    pub fn leave_photo(&self) -> Result<()> {
        let mut last = "";
        let mut seen = Vec::new();
        for _ in 0..12 {
            last = self.state()?;
            seen.push(last);
            match last {
                "gameplay" | "idle" => return Ok(()),
                "scripted" => {
                    // Our camera (set_cam keeps one per session) deactivated
                    // (SET_CAM_ACTIVE 0), then script cameras off
                    // (RENDER_SCRIPT_CAMS 0). After a while in photo mode the
                    // second alone is ignored (2026-12-09: still scripted
                    // 10 s later). set_cam activates it again.
                    let handle = std::fs::read_to_string(self.run_dir()?.join("cam.handle")).unwrap_or_default();
                    let handle = handle.trim();
                    let mut lines = String::new();
                    if !handle.is_empty() {
                        lines.push_str(&format!("ncall 0x9EC7FF3778D6A435 {handle} 0\n"));
                    }
                    lines.push_str("ncall 0x1B6BD1B0CCD7EE98 0 0 0 1 0 0");
                    let want = lines.lines().count();
                    self.cmd_until(&lines, |s| s.lines().filter(|l| l.starts_with("ret") || l.starts_with("error")).count() >= want, 6.0)?;
                    secs(0.5);
                    continue;
                }
                "pause" => self.press("Options", 0.4)?,
                _ => self.press("Circle", 0.4)?,
            }
            secs(2.0);
        }
        bail!("could not get back to gameplay (state: {last}; on the way: {})", seen.join(", "))
    }

    /// Teleport, clock, weather, heading, wait for the fade-in, the fixed
    /// camera, settle, photo mode. Each step checked.
    /// Only the fixed camera, moved to `cam`; no teleport, no photo mode.
    pub fn cam(&self, cam: &[f64; 7]) -> Result<()> {
        let cam: Vec<String> = cam.iter().map(|v| v.to_string()).collect();
        self.sh(&format!("set_cam {}", cam.join(" "))).map(|_| ())
    }

    pub fn goto(&self, spot: &Spot, log: &mut dyn FnMut(String)) -> Result<()> {
        self.place(spot, log)?;
        log("  photo mode".into());
        self.enter_photo()
    }

    /// Teleport, clock, weather, heading, wait for the fade-in, the fixed
    /// camera, settle; no photo mode.
    pub fn place(&self, spot: &Spot, log: &mut dyn FnMut(String)) -> Result<()> {
        let [x, y, z] = spot.tp;
        let mut held = false;
        let mut p = [0.0; 3];
        for _ in 0..10 {
            self.ask(&format!("tp {x} {y} {z}"), "teleported")?;
            secs(0.8);
            p = self.pos()?;
            if (p[0] - x).abs() < 1.0 && (p[1] - y).abs() < 1.0 {
                held = true;
                break;
            }
        }
        ensure!(held, "the teleport did not hold: pos {p:?}");
        let [h, m] = spot.time;
        self.ask(&format!("time {h} {m}\npauseclock 1\nweather {}\nheading {}\nclock", spot.weather, spot.heading), "clock ")?;
        let mut faded = false;
        for _ in 0..40 {
            let s = self.ask("ncall 0x0430B50DC8065BD9", "ret")?;
            if s.lines().any(|l| l.starts_with("ret 0x1")) {
                faded = true;
                break;
            }
            secs(0.5);
        }
        ensure!(faded, "the screen never faded back in");
        let cam: Vec<String> = spot.cam.iter().map(|v| v.to_string()).collect();
        log(format!("  {}", self.sh(&format!("set_cam {}", cam.join(" ")))?));
        sleep(Duration::from_secs(spot.settle));
        let p = self.pos()?;
        ensure!((p[0] - x).abs() < 1.5 && (p[1] - y).abs() < 1.5, "moved off the spot: pos {p:?}");
        Ok(())
    }
}

/// The newest `frame-N.png` the game's capture saved: its number (0 when
/// none) and path.
fn newest_frame(frames: &Path) -> (u64, Option<PathBuf>) {
    let mut best = (0, None);
    if let Ok(d) = std::fs::read_dir(frames) {
        for e in d.filter_map(Result::ok) {
            let p = e.path();
            let n = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("frame-")?.strip_suffix(".png")?.parse::<u64>().ok());
            if let Some(n) = n
                && n > best.0
            {
                best = (n, Some(p));
            }
        }
    }
    best
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::pick_exe;

    const LAST: Option<&str> = Some("/games/title.exe\n");

    #[test]
    fn a_set_macbox_exe_needs_nothing_added() {
        let yes = |_: &str| true;
        assert_eq!(pick_exe(&["MACBOX_EXE=/x.exe".into()], None, None, LAST, yes).unwrap(), None);
        assert_eq!(pick_exe(&[], Some("/x.exe"), None, LAST, yes).unwrap(), None);
        assert_eq!(pick_exe(&[], None, Some("# c\nexport MACBOX_EXE=\"/x.exe\"\n"), LAST, yes).unwrap(), None);
    }

    #[test]
    fn falls_back_to_the_title_macbox_sh_remembered() {
        let yes = |_: &str| true;
        let want = Some("/games/title.exe".to_owned());
        assert_eq!(pick_exe(&[], None, None, LAST, yes).unwrap(), want);
        // Empty values do not count as set.
        assert_eq!(pick_exe(&["MACBOX_EXE=".into()], Some(" "), Some("MACBOX_EXE=''\nOTHER=1"), LAST, yes).unwrap(), want);
    }

    #[test]
    fn no_game_is_a_clear_error() {
        let err = pick_exe(&[], None, None, None, |_| true).unwrap_err().to_string();
        assert!(err.starts_with("no game set: set MACBOX_EXE="), "{err}");
        // A remembered title that is gone does not count.
        assert!(pick_exe(&[], None, None, LAST, |_| false).is_err());
    }
}
