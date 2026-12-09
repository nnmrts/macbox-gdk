//! `cargo xtask suite ui`: a small local web page for the suite. Plain HTTP
//! on 127.0.0.1, one thread per connection. Runs are `suite run` child
//! processes writing to `$GAME_OUT/suite/<id>/`; the page reads their
//! results.json and progress.log. The selection the page keeps lives in
//! `$GAME_OUT/suite/selection.json` (spots.toml stays as written).
//!
//! Live reload: the page is read from `ui.html` on disk at every load, and
//! the server rebuilds and restarts itself when xtask's sources change. The
//! page reloads when the server, `ui.html` or spots.toml changed (`version`
//! in /api/status). Runs are detached (their pid in `<run>/pid`), so a
//! restart neither stops nor loses them.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use super::config;
use super::game::game_out;

/// The page as built in, for when `ui.html` is not on disk.
const PAGE: &str = include_str!("ui.html");

struct Active {
    id: String,
    pid: u32,
}

/// Whether process `pid` is still there.
fn alive(pid: u32) -> bool {
    Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The newest file modification time under `paths` (files or folders), in
/// nanoseconds since the epoch.
fn newest(paths: &[PathBuf]) -> u128 {
    let mut t = 0;
    for p in paths {
        for e in walkdir::WalkDir::new(p).into_iter().filter_map(Result::ok) {
            if let Some(m) = e.metadata().ok().and_then(|m| m.modified().ok())
                && let Ok(d) = m.duration_since(std::time::UNIX_EPOCH)
            {
                t = t.max(d.as_nanos());
            }
        }
    }
    t
}

/// What the page reloads on: this server's binary, the page, spots.toml.
fn version(root: &Path) -> String {
    let exe = std::env::current_exe().map(|p| newest(&[p])).unwrap_or(0);
    let page = newest(&[root.join("xtask/src/suite/ui.html")]);
    let spots = newest(&[root.join("tools/macos/game/suite/spots.toml")]);
    format!("{exe:x}-{page:x}-{spots:x}")
}

/// Rebuilds xtask when its sources change and restarts this server in
/// place (same pid and arguments).
fn watch_sources(root: PathBuf) {
    let srcs = [root.join("xtask/src"), root.join("xtask/Cargo.toml")];
    let mut seen = newest(&srcs);
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = newest(&srcs);
        if now == seen {
            continue;
        }
        // Let a burst of edits finish.
        std::thread::sleep(Duration::from_millis(500));
        seen = newest(&srcs);
        println!("suite ui: sources changed, rebuilding");
        let ok = Command::new("cargo").args(["build", "-p", "xtask", "--offline"]).current_dir(&root).status().is_ok_and(|s| s.success());
        if !ok {
            println!("suite ui: the build failed; still serving the old one");
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let args: Vec<String> = std::env::args().skip(1).collect();
            println!("suite ui: restarting");
            if let Ok(exe) = std::env::current_exe() {
                let e = Command::new(exe).args(args).current_dir(&root).exec();
                println!("suite ui: could not restart: {e}");
            }
        }
    }
}

/// The run a previous server started that is still going.
fn adopt(base: &Path) -> Option<Active> {
    let mut ids: Vec<String> = std::fs::read_dir(base).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| valid_id(n)).collect();
    ids.sort();
    // Newest first; only run folders have a pid file.
    ids.into_iter().rev().find_map(|id| {
        let pid: u32 = std::fs::read_to_string(base.join(&id).join("pid")).ok()?.trim().parse().ok()?;
        alive(pid).then_some(Active { id, pid })
    })
}

struct State {
    root: PathBuf,
    /// `$GAME_OUT/suite`.
    base: PathBuf,
    active: Mutex<Option<Active>>,
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

struct Response {
    code: u16,
    kind: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn json(v: &Value) -> Response {
        Response { code: 200, kind: "application/json", body: serde_json::to_vec(v).unwrap_or_default() }
    }

    fn error(code: u16, msg: impl std::fmt::Display) -> Response {
        let body = serde_json::to_vec(&json!({"error": msg.to_string()})).unwrap_or_default();
        Response { code, kind: "application/json", body }
    }
}

pub fn serve(root: &Path, port: u16) -> Result<()> {
    let base = game_out().join("suite");
    std::fs::create_dir_all(&base).with_context(|| format!("creating {}", base.display()))?;
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("listening on port {port}"))?;
    println!("suite ui: http://localhost:{port}/ (results in {})", base.display());
    let active = adopt(&base);
    if let Some(a) = &active {
        println!("suite ui: run {} is still going (pid {})", a.id, a.pid);
    }
    let state = Arc::new(State { root: root.to_owned(), base, active: Mutex::new(active) });
    let src = root.to_owned();
    std::thread::spawn(move || watch_sources(src));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            if let Err(e) = connection(stream, &state) {
                eprintln!("suite ui: {e:#}");
            }
        });
    }
    Ok(())
}

fn connection(stream: TcpStream, state: &State) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut out = stream.try_clone()?;
    let res = match read_request(stream) {
        Ok(req) => route(state, &req).unwrap_or_else(|e| Response::error(500, format!("{e:#}"))),
        Err(e) => Response::error(400, format!("{e:#}")),
    };
    let reason = match res.code {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        res.code,
        res.kind,
        res.body.len()
    );
    out.write_all(head.as_bytes())?;
    out.write_all(&res.body)?;
    out.flush()?;
    Ok(())
}

fn read_request(stream: TcpStream) -> Result<Request> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or_else(|| anyhow!("empty request"))?.to_owned();
    let target = parts.next().ok_or_else(|| anyhow!("no path"))?;
    let path = target.split(['?', '#']).next().unwrap_or("/").to_owned();
    let mut len = 0usize;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().context("bad Content-Length")?;
        }
    }
    if len > 1 << 20 {
        bail!("body too large");
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok(Request { method, path, body })
}

fn route(state: &State, req: &Request) -> Result<Response> {
    let segs: Vec<String> = req.path.trim_start_matches('/').split('/').map(decode).collect();
    let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
    Ok(match (req.method.as_str(), segs.as_slice()) {
        ("GET", [""]) => {
            let body = std::fs::read(state.root.join("xtask/src/suite/ui.html")).unwrap_or_else(|_| PAGE.as_bytes().to_vec());
            Response { code: 200, kind: "text/html; charset=utf-8", body }
        }
        ("GET", ["api", "config"]) => {
            let cfg = config::load(&state.root)?;
            Response::json(&json!({"spots": cfg.spots}))
        }
        ("GET", ["api", "selection"]) => Response::json(&selection(state)?),
        ("POST", ["api", "selection"]) => {
            let v: Value = serde_json::from_slice(&req.body).context("selection: not JSON")?;
            if !v.is_object() {
                return Ok(Response::error(400, "selection: expected an object"));
            }
            // Remember which tests existed, so tests added to spots.toml later
            // start from their enabled flag (`selection`).
            let mut v = v;
            v["known"] = json!(all_tests(&config::load(&state.root)?));
            let path = state.base.join("selection.json");
            std::fs::write(&path, serde_json::to_vec_pretty(&v)?).with_context(|| format!("writing {}", path.display()))?;
            Response::json(&json!({"ok": true}))
        }
        ("POST", ["api", "run"]) => start(state, &req.body)?,
        ("POST", ["api", "stop"]) => stop(state)?,
        ("GET", ["api", "status"]) => {
            let id = active_id(state);
            Response::json(&json!({"active": id.is_some(), "id": id, "version": version(&state.root)}))
        }
        ("GET", ["api", "runs"]) => Response::json(&runs(state)?),
        ("GET", ["api", "runs", id]) => match run_detail(state, id)? {
            Some(v) => Response::json(&v),
            None => Response::error(404, format!("no run {id}")),
        },
        ("GET", ["files", id, rest @ ..]) if !rest.is_empty() => file(state, id, rest)?,
        ("GET" | "POST", _) => Response::error(404, format!("no route {}", req.path)),
        _ => Response::error(405, format!("method {} not allowed", req.method)),
    })
}

/// `%XX` decoding for path segments.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A run id is a single plain folder name.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && !id.contains(['/', '\\']) && !id.starts_with('.')
}

/// The id of the active run, after reaping it if it has ended.
fn active_id(state: &State) -> Option<String> {
    let mut guard = state.active.lock().unwrap_or_else(|e| e.into_inner());
    let ended = match guard.as_ref() {
        Some(a) => !alive(a.pid),
        // A run started from the command line after this server.
        None => {
            *guard = adopt(&state.base);
            return guard.as_ref().map(|a| a.id.clone());
        }
    };
    if ended {
        *guard = None;
        return None;
    }
    guard.as_ref().map(|a| a.id.clone())
}

/// Every test as `spot:test`.
fn all_tests(cfg: &config::Config) -> Vec<String> {
    cfg.spots.iter().flat_map(|s| s.tests.iter().map(move |t| format!("{}:{}", s.id, t.id))).collect()
}

/// The saved selection, with tests added to spots.toml since it was saved
/// ticked where enabled there; or, with none saved, one made from
/// spots.toml's enabled flags.
fn selection(state: &State) -> Result<Value> {
    let cfg = config::load(&state.root)?;
    if let Ok(text) = std::fs::read(state.base.join("selection.json"))
        && let Ok(mut v) = serde_json::from_slice::<Value>(&text)
        && v.is_object()
    {
        let mut tests = strings(&v["tests"]);
        // Saved before `known` existed: count what it lists as known.
        let known = if v["known"].is_array() { strings(&v["known"]) } else { tests.clone() };
        for s in &cfg.spots {
            for t in s.tests.iter().filter(|t| t.enabled) {
                let key = format!("{}:{}", s.id, t.id);
                if !known.contains(&key) && !tests.contains(&key) {
                    tests.push(key);
                }
            }
        }
        v["tests"] = json!(tests);
        return Ok(v);
    }
    let spots: Vec<&str> = cfg.spots.iter().filter(|s| s.enabled).map(|s| s.id.as_str()).collect();
    let tests: Vec<String> = cfg
        .spots
        .iter()
        .flat_map(|s| s.tests.iter().filter(|t| t.enabled).map(move |t| format!("{}:{}", s.id, t.id)))
        .collect();
    Ok(json!({"spots": spots, "tests": tests, "launch": false, "stop": false, "env": ""}))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn stamp() -> String {
    let o = Command::new("date").arg("+%Y%m%d-%H%M%S").output();
    o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default()
}

/// POST /api/run: `suite run` as a child process with a fixed results folder.
fn start(state: &State, body: &[u8]) -> Result<Response> {
    let v: Value = serde_json::from_slice(body).context("run: not JSON")?;
    let spots = strings(&v["spots"]);
    let tests = strings(&v["tests"]);
    let bad = |s: &String| s.is_empty() || s.contains([',', ' ']);
    if spots.is_empty() || tests.is_empty() {
        return Ok(Response::error(400, "choose at least one spot and one test"));
    }
    if spots.iter().chain(&tests).any(bad) {
        return Ok(Response::error(400, "ids may not be empty or contain commas or spaces"));
    }
    let env = v["env"].as_str().unwrap_or("").trim().to_owned();
    if let Some(w) = env.split_whitespace().find(|w| !w.contains('=') || w.starts_with('=')) {
        return Ok(Response::error(400, format!("env: `{w}` is not VAR=value")));
    }
    let mut guard = state.active.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = guard.as_ref()
        && alive(a.pid)
    {
        return Ok(Response::error(409, format!("run {} is still going", a.id)));
    }
    let base_id = stamp();
    if base_id.is_empty() {
        bail!("no timestamp from date");
    }
    let mut id = base_id.clone();
    let mut n = 2;
    while state.base.join(&id).exists() {
        id = format!("{base_id}-{n}");
        n += 1;
    }
    let out = state.base.join(&id);
    std::fs::create_dir_all(&out)?;
    // Detached (sh starts it in the background and exits), so it outlives
    // this server's restarts; its pid is all the server keeps.
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "log=$1; shift; \"$@\" >\"$log\" 2>&1 </dev/null & echo $!", "sh"]);
    cmd.arg(out.join("console.log"));
    cmd.arg(std::env::current_exe().context("finding xtask's own path")?);
    cmd.args(["suite", "run", "--spots", &spots.join(","), "--tests", &tests.join(",")]);
    if v["launch"] == true {
        cmd.arg("--launch");
    }
    if v["stop"] == true {
        cmd.arg("--stop");
    }
    if v["baseline"] == true {
        cmd.arg("--baseline");
    }
    if !env.is_empty() {
        cmd.args(["--env", &env]);
    }
    cmd.arg("--out").arg(&out).current_dir(&state.root);
    let o = cmd.stdin(Stdio::null()).output().context("starting suite run")?;
    let pid: u32 = String::from_utf8_lossy(&o.stdout).trim().parse().context("starting suite run: no pid")?;
    std::fs::write(out.join("pid"), format!("{pid}\n"))?;
    println!("suite ui: run {id} started (pid {pid})");
    *guard = Some(Active { id: id.clone(), pid });
    Ok(Response::json(&json!({"ok": true, "id": id})))
}

/// POST /api/stop: kills the active run and marks it stopped.
fn stop(state: &State) -> Result<Response> {
    let mut guard = state.active.lock().unwrap_or_else(|e| e.into_inner());
    let Some(a) = guard.take() else {
        return Ok(Response::error(409, "no run is going"));
    };
    let _ = Command::new("kill").args(["-9", &a.pid.to_string()]).status();
    for _ in 0..30 {
        if !alive(a.pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let dir = state.base.join(&a.id);
    let path = dir.join("results.json");
    match read_json(&path) {
        Some(mut r) if r["state"] == "running" => {
            r["state"] = json!("stopped");
            let _ = std::fs::write(&path, serde_json::to_vec_pretty(&r)?);
        }
        Some(_) => {}
        // Killed before it wrote anything: keep it in the history.
        None => {
            let _ = std::fs::write(&path, serde_json::to_vec_pretty(&json!({"state": "stopped", "spots": []}))?);
        }
    }
    if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(dir.join("progress.log")) {
        let _ = writeln!(log, "stopped from the suite page");
    }
    println!("suite ui: run {} stopped", a.id);
    Ok(Response::json(&json!({"ok": true, "id": a.id})))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A run's state, with "running" read as "interrupted" when no process
/// carries it any more.
fn state_of(r: &Value, id: &str, active: Option<&str>) -> String {
    let s = r["state"].as_str().unwrap_or("unknown");
    if s == "running" && active != Some(id) { "interrupted".into() } else { s.into() }
}

/// GET /api/runs: newest first, with counts and each test's value and status.
fn runs(state: &State) -> Result<Value> {
    let active = active_id(state);
    let mut ids: Vec<String> = std::fs::read_dir(&state.base)
        .with_context(|| format!("reading {}", state.base.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| valid_id(id))
        .collect();
    ids.sort_by(|a, b| b.cmp(a));
    let mut list = Vec::new();
    for id in ids {
        let dir = state.base.join(&id);
        let Some(r) = read_json(&dir.join("results.json")) else {
            if active.as_deref() == Some(id.as_str()) {
                list.push(json!({"id": id, "state": "starting", "counts": {}, "tests": {}}));
            }
            continue;
        };
        let mut counts = serde_json::Map::new();
        for k in ["pass", "fail", "info", "error"] {
            counts.insert(k.into(), json!(0));
        }
        let mut tests = serde_json::Map::new();
        for s in r["spots"].as_array().into_iter().flatten() {
            for t in s["tests"].as_array().into_iter().flatten() {
                let status = t["status"].as_str().unwrap_or("error");
                let c = counts.entry(status).or_insert(json!(0));
                *c = json!(c.as_u64().unwrap_or(0) + 1);
                let key = format!("{}:{}", s["id"].as_str().unwrap_or(""), t["id"].as_str().unwrap_or(""));
                tests.insert(key, json!({"value": t["value"], "status": status}));
            }
        }
        list.push(json!({
            "id": id, "started": r["started"], "finished": r["finished"],
            "state": state_of(&r, &id, active.as_deref()), "error": r["error"],
            "launch": r["launch"], "env": r["env"], "counts": counts, "tests": tests,
        }));
    }
    Ok(Value::Array(list))
}

/// GET /api/runs/<id>: results.json, the plan (spots.json), progress.log.
fn run_detail(state: &State, id: &str) -> Result<Option<Value>> {
    if !valid_id(id) {
        return Ok(None);
    }
    let dir = state.base.join(id);
    if !dir.is_dir() {
        return Ok(None);
    }
    let active = active_id(state);
    let mut r = read_json(&dir.join("results.json")).unwrap_or_else(|| json!({"state": "starting", "spots": []}));
    r["state"] = json!(state_of(&r, id, active.as_deref()));
    r["id"] = json!(id);
    r["active"] = json!(active.as_deref() == Some(id));
    r["plan"] = read_json(&dir.join("spots.json")).unwrap_or(json!([]));
    let mut log = std::fs::read_to_string(dir.join("progress.log")).unwrap_or_default();
    let console = std::fs::read_to_string(dir.join("console.log")).unwrap_or_default();
    // Anything the child printed that progress.log lacks (a panic, a clap error).
    let extra: Vec<&str> = console.lines().filter(|l| !l.trim().is_empty() && !log.contains(l)).collect();
    if !extra.is_empty() {
        log.push_str(&extra.join("\n"));
        log.push('\n');
    }
    r["log"] = json!(log);
    Ok(Some(r))
}

/// GET /files/<id>/<path>: a PNG from a run's folder.
fn file(state: &State, id: &str, rest: &[&str]) -> Result<Response> {
    if !valid_id(id) {
        return Ok(Response::error(400, "bad run id"));
    }
    let rel: PathBuf = rest.iter().collect();
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Ok(Response::error(400, "bad path"));
    }
    if !rel.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        return Ok(Response::error(404, "only PNG files are served"));
    }
    match std::fs::read(state.base.join(id).join(&rel)) {
        Ok(body) => Ok(Response { code: 200, kind: "image/png", body }),
        Err(_) => Ok(Response::error(404, format!("no file {}", rel.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(decode("a%20b"), "a b");
        assert_eq!(decode("%2e%2E"), "..");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
    }

    #[test]
    fn run_ids_are_plain_names() {
        assert!(valid_id("20261209-101500"));
        assert!(!valid_id(".."));
        assert!(!valid_id("a/b"));
        assert!(!valid_id(""));
        assert!(!valid_id(".hidden"));
    }
}
