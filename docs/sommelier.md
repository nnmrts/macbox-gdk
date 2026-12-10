# Sommelier hub and the game suite gate

[Sommelier](https://github.com/v0lumehi/sommelier) (MIT) coordinates coding agents: they push branches, its lander batches them, runs checks and pushes main. This page covers the hub on the owner's Mac and the game suite as the lander's repository check.

## The hub

- Binary: `~/Library/Application Support/sommelier/bin/sommelier`, built from the Sommelier source (`cargo build --release` in its `bus/` folder). The dashboard files sit next to it in `bin/ui/`, where the hub finds them.
- Data: `~/Library/Application Support/sommelier/data/` (owner-only, mode 700): `bus.jsonl` (the message log), `tokens.json` (salted token hashes), `hub.log`, `hub.pid`.
- Start it, bound to the loopback address only:

```sh
S="$HOME/Library/Application Support/sommelier"
cd "$S/data" && nohup "$S/bin/sommelier" serve --listen 127.0.0.1:7300 --data "$S/data" >> "$S/data/hub.log" 2>&1 < /dev/null &
echo $! > "$S/data/hub.pid"
```

- Stop it: `kill "$(cat "$S/data/hub.pid")"`. Stopping is safe at any time; clients reconnect.
- Check it: `SOMMELIER_URL=ws://127.0.0.1:7300 SOMMELIER_TOKEN_FILE="$S/data/orchestrator.token" "$S/bin/sommelier" whoami` prints `owner orchestrator`. The dashboard is on http://localhost:7300/.
- To keep it running across logins, a LaunchAgent (`~/Library/LaunchAgents/<label>.plist` with the `serve` command above as `ProgramArguments`, `KeepAlive`, and `hub.log` as `StandardOutPath` and `StandardErrorPath`, loaded with `launchctl bootstrap gui/$(id -u) <plist>`) does what the `nohup` line does. None is installed.

## Tokens

- The owner's orchestrator token is in `data/orchestrator.token` (mode 600). That is the path Sommelier's `swarm/env.sh` expects when `SOMMELIER_DATA` is the data folder above.
- A member token: `"$S/bin/sommelier" token add NAME --data "$S/data"`. It prints the token once; hand it over privately. `token rotate`, `token revoke` and `token list` work while the hub runs.

## The gate

`tools/macos/game/suite/gate.sh` runs the game suite (`cargo xtask suite run --launch`, the enabled spots and tests of `spots.toml`) on the checked-out tree. It closes the game afterwards and prints a short summary: counts, then each failing test with its value and limits. Results and frames stay on this Mac in `~/Library/Caches/macbox-gdk/game/suite/<time>/`. Exit codes:
- 0: every test passed (or only reported a value).
- 1: a test failed or errored, or the run broke.
- 2: refused because of a setup error (`SOMMELIER_RUNS` not set, `jq` missing), with exactly one line `macbox-gate: refused: <reason>`. Suite output the gate passes on has that marker defused, so only a real refusal carries it.

It never refuses because the Mac is busy: while the hold file or Sommelier's pause file exists, the game already runs, or another run holds the lock, it waits, without a time limit, and prints `macbox-gate: waiting (<s> s): <reason>` every 10 minutes. The lander has no time limit on the check either, so it simply pauses: nothing lands meanwhile, and no batch is retried, split or blamed for the wait.

Lander settings:
- `SOMMELIER_REPO_CHECK='sh tools/macos/game/suite/gate.sh'`. The lander (`swarm/lander-lib.sh`) runs it as `sh -c "$SOMMELIER_REPO_CHECK"` in its landing checkout (`SOMMELIER_INTEGRATE`) at the rebased batch, with its own environment, before the cargo tests. There is no time limit, and its output goes to the lander log. Any non-zero exit fails the batch at `repo-check`, and the lander then splits the batch to find the culprit, unless the output matches `LANDER_INFRA_PATTERNS` (next section).
- `SOMMELIER_RUNS` must be set (the lander exports it). The gate takes Sommelier's run lock, the folder `$SOMMELIER_RUNS/.lock` with `pid`, `label` (`game-suite`) and `secs` files. It is a `mkdir` lock, not `flock`, and it is the same one `run-title.sh` and the lander's `SOMMELIER_GPU_CRATES` tests take. The gate waits for it and takes it over from a dead owner, as `run-title.sh` does.
- Optional: `MACBOX_SUITE_SPOTS`, `MACBOX_SUITE_TESTS` (as `spot:test`) and `MACBOX_SUITE_ENV` override the suite's selection and launch environment.
- Optional: `MACBOX_SUITE_RATCHET=1` judges by "no test worse than main" instead of fixed limits, and the owner's override file `$SOMMELIER_RUNS/landing.override` lands a blocked batch anyway. Both are in [suite.md](suite.md) ("The ratchet", "The owner's override"). The gate posts its verdicts, overrides, waits and its list of tests on the hub's `gate` topic ("What the gate posts on the hub"). A ratchet refusal (a test errored, the run broke off, the machine was busy) carries the same `macbox-gate: refused` marker.

## Refusals and retries

How the lander treats a failed check (`lander_verify` and `lander_land_or_split` in `swarm/lander-lib.sh`): when the output matches `LANDER_INFRA_PATTERNS` (`grep -aiE`), it waits `LANDER_RETRY_WAIT_SEC` (120) and reruns every check, at most `LANDER_INFRA_RETRIES` times (1); after that the batch is split, and a blamed branch goes to `$SOMMELIER_RUNS/landing.failed` and leaves the queue until the coordinator queues it again.

Since the gate waits while the Mac is busy, only its setup errors refuse. Add the marker to the default patterns so that a setup error is retried once instead of blaming the batch (setting the variable replaces the default, so the first five patterns repeat it):

```sh
LANDER_INFRA_PATTERNS='timed out|No space left|could not lock|failed to fetch|LNK1102|macbox-gate: refused'
```

## The hold habit

- Before playing on this Mac: `touch ~/.macbox-suite-hold`. After: `rm ~/.macbox-suite-hold`.
- The gate also waits while the game already runs or while Sommelier's pause file `$SOMMELIER_RUNS/.pause` exists.
- While it waits, the lander waits with it, however long the hold lasts.

## Notes

- Sommelier's swarm scripts are written for Git Bash on Windows (`run-title.sh` and `watchdog.sh` use `taskkill` and PowerShell). A macOS port of the lander (`lander.sh`, `lander-lib.sh`, `run-title.sh`, `env.sh` and a new `os.sh`) exists only on a local branch of a Sommelier clone, not upstream. It was tested with a throwaway repository, not with this one. `watchdog.sh` is not ported. The same branch fixes an upstream lander bug: when the first half of a split batch failed and split again, the branches of the second half were dropped untested and unreported.
- The lander holds branches that change `.sh` files for the owner's approval, so changes to the gate and the game scripts need it. Changes to the suite's Rust code (`xtask/src/suite/`) do not.

## Owner's remaining steps

1. Host the hub for members on a small rented server, not on this Mac: Sommelier's Linux build as a service listening on `127.0.0.1:7300`, with Caddy in front for HTTPS and a firewall that lets in only web traffic. Members then use `SOMMELIER_URL=wss://<host>`. This Mac only connects outward (the lander and the gate pull from git); nothing connects to it.
2. Create a member token per person or agent and hand each over privately.
3. Get the suite and the gate (now on `integrate`) onto the central repository's main, then push.
4. Set up the lander (`SOMMELIER_INTEGRATE`, `SOMMELIER_RUNS`, `SOMMELIER_REPO_CHECK`) and watch the first gated run.
