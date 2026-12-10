# The game test suite

## Before your first run

- The suite needs to know the title's executable. It reads `MACBOX_EXE` from the environment or from `.env` at the repo root (`MACBOX_EXE=/path/to/title.exe`). Without either, it uses the title `./macbox.sh` last started.
- Give your terminal app the Screen Recording permission (System Settings, Privacy & Security). Without it, the burst tests capture the desktop or black frames.
- A run takes over the Mac: the full suite takes about 25 minutes. Keep the game window uncovered and don't use the Mac meanwhile.
- `--launch` makes a diagnostics build first, so the first run starts with a rebuild.
- Results go to `~/Library/Caches/macbox-gdk/game/suite/<time>/`. `cargo xtask suite ui` shows them on http://localhost:8765/.

## How it works

The suite drives the running game to fixed spots and measures known rendering bugs there. It runs on macOS against a diagnostics build, since the trainer and the in-game capture exist only with the `diagnostics` feature, which `tools/macos/game/launch.sh` turns on.

The pieces:
- `xtask/src/suite/`: the code.
	- `mod.rs`: the CLI.
	- `config.rs`: `spots.toml`'s schema.
	- `run.rs`: one run.
	- `game.rs`: driving the game.
	- `checks.rs`: the image measures.
	- `ui.rs` and `ui.html`: the web page.
- `tools/macos/game/suite/spots.toml`: the spots, their tests and limits, and the noise baseline's place. Its header documents every field and test kind.
- `tools/macos/game/lib.sh`: shell helpers the suite calls, such as `set_cam`, `game_shot`, `picture_rect` and `final_cam`.

## Using it

- `cargo xtask suite run`: runs the enabled spots and tests in the running game.
	- `--spots a,b` and `--tests spot:test,...`: choose which.
	- `--launch`: starts a fresh game first. `--env "VAR=value ..."` adds launch environment.
	- `--stop`: ends the game afterwards.
	- `--baseline`: measures the noise baseline again first.
	- `--out DIR`: the results folder.
- `cargo xtask suite ui [--port 8765]`: serves the page on http://localhost:8765/. It lists the spots and tests with their limits, and it can start and stop runs and show results with their frames and history. Its run options are:
	- "Fresh launch first".
	- "Stop the game afterwards".
	- "Extra environment for the launch".
	- "Reset noise baseline". This box is never saved and unticks itself once a run starts.
- `cargo xtask suite list`: the spots and tests with their enabled flags and limits. It only reads the config.
- `cargo xtask suite state`: prints the running game's state (see below).

The page keeps its selection in `$GAME_OUT/suite/selection.json`. Tests added to `spots.toml` later start from their `enabled` flag. `$GAME_OUT` defaults to `~/Library/Caches/macbox-gdk/game`.

### Results

Each run gets `$GAME_OUT/suite/<YYYYMMDD-HHMMSS>/`:
- `results.json`: the run's state (`running`, `done`, `error`, `stopped`), the baseline it used, and per spot and test: status, value, note, limits and frames.
- `progress.log`: one timestamped line per step. This is the file to follow live.
- `console.log`: the run process's own output (panics, clap errors). Only runs started from the page have it.
- `pid`: the run's process id. Only runs started from the page have it.
- `spots.json`: the plan as chosen.
- `<spot>/<test>/`: the test's frames and outputs.
	- `sanity`: `frame.png`, `motion/0..2/NN.png`, and the heat map `motion.png`.
	- `spikes`: `heat.png`.
	- `vertical_bar`: `barN.png` with the edges outlined.

`$GAME_OUT/suite/baseline/` holds the current noise baseline: `noise.json` (sigma, cut, moving share, when, where), `frames/0..2/`, and `motion.png`.

A test's status is `pass` or `fail` against its `min` / `max`. It is `info` when it has neither, and `error` when it produced no value. `sanity` sets its own status (see below).

## How a run goes

1. Checks that a game runs, or launches one with `launch.sh` and then `world.sh`.
2. Hides the FPS overlay: trainer `hud off`. An older build without the command logs "FPS overlay stays on" and the run goes on.
3. The noise baseline. It is measured again when asked, or when `suite/baseline/noise.json` is missing. Otherwise the saved one is used. Measuring means:
	1. Go to `[baseline]` in `spots.toml` and enter photo mode.
	2. Capture three clips of 30 consecutive frames, 3 s apart.
	3. Sigma is the noise in those frames (see Measures). The cut is 3 sigma.
	4. Write `noise.json` and leave photo mode.
4. Each spot:
	1. Goes straight to the first enabled test's place. A test can override `tp`, `heading`, `time` and `cam`. Going there means teleporting (retried until it holds), setting the clock and pausing it, the weather and the heading, waiting for the screen to fade in, setting the fixed camera, waiting `settle` seconds, checking the player is still there, and entering photo mode with its UI hidden.
	2. Runs the tests in order. A test whose place differs from the current one leaves photo mode and moves first.
	3. Leaves photo mode at the end.

	A spot it cannot reach marks all its tests `error` and the run moves on.
5. Shows the FPS overlay again (`hud on`), and stops the game if asked.

## Game control

### The trainer channel

Lines written to `$(run_dir)/frames/cmd` run inside the game, in order, on a thread of their own. The file is then removed and the replies are appended to `frames/cmd.out`. `game.rs` empties `cmd.out`, writes `cmd`, and polls `cmd.out` for the reply it waits for. Errors come back as lines starting `error`. The full command list is in the doc comment above `trainer_poll` in `crates/gdk-gpu/src/capture.rs`.

The suite uses:
- `tp x y z`, `pos`, `heading h`.
- `time h m`, `pauseclock 1`, `clock`, `weather name`.
- `ncall 0xID cells...`: calls any native. The suite calls the game timer, the camera-rendering flags, screen faded in, and the script camera natives.
- `water x y z`, `misses [reset]`.
- `hud on|off`: shows or hides the FPS overlay, like F1 does.

`$GAME_OUT/current` names the latest game run's folder (`run_dir`).

Native ids and their parameter types come from the title's native database in [ScriptHook VI](https://github.com/modpapi/scripthook-vi) (CC BY 4.0, see [provenance.md](provenance.md#credits)), as copied into ViceHook's `data/natives-1794606036.json`. Its keys are native names. Each entry has `id`, `params` and `namespace`.

### Buttons

`press BUTTON` writes a PS5 button name to `$(run_dir)/keys` (`MACBOX_KEYS_FILE`), holds it, then empties the file. The names are `Cross`, `Circle`, `Square`, `Triangle`, `Options`, `Create`, `L1`, `R1`, `L3`, `R3`, `DpadUp`, `DpadDown`, `DpadLeft` and `DpadRight` (`ps5_button` in `crates/gdk-hle/src/modules/gameinput.rs`). `MACBOX_KEYS` takes the same names. Pressed this way, they only ever reach the stand-in pad, never the keyboard device. Use only these names in the suite and the scripts; the channel still takes keyboard names for older callers.

### Game state

`Game::state` reads four natives in one trainer request. Two of them are unnamed in the ViceHook table, and were found on 2026-12-09 by calling every argument-free yes/no native in each state. Each state was checked on screen before and after, over 12 samples:

| State | `0x720E1FEEB8C2F549` | `0xF43518F1377A2AB1` | Cinematic cam | Gameplay cam |
|---|---|---|---|---|
| gameplay | 0 | 0 | 0 | 1 |
| idle (idle camera) | 0 | 0 | 1 | 0 |
| scripted (our fixed camera) | 0 | 0 | 0 | 0 |
| pause | 1 | 0 | any | any |
| photo-ui / photo | 1 | 1 | 0 | 0 |

No native tells photo mode's UI shown from hidden, so only that step takes an in-game screenshot. The box x 1020–1270, y 440–670 (1280x720 coordinates) has at least 500 pixels of brightness 236 or more when the UI shows (about 1800). Hidden, it has 0, or a few hundred with a bright sky.

Do not call unknown natives blindly while in the pause menu: `_CLOSE_ALL_UIAPPS` (`0xDCF3A5ED52848F08`), an argument-free yes/no native, closes it.

### Moving between states

- Gameplay or idle → `Options` → pause.
- Pause → `Square` → photo-ui.
- photo-ui → `Triangle` → photo (hidden).
- photo → `Circle` → photo-ui → `Circle` → pause → `Options` → gameplay.

`enter_photo` and `leave_photo` read the state before each step: up to 12 steps, 2 s apart. When `leave_photo` lands in `scripted`, it deactivates our camera (`SET_CAM_ACTIVE` 0) and then turns script cameras off (`RENDER_SCRIPT_CAMS` 0). If it gives up, its error lists every state it passed through.

### The fixed camera (`set_cam`)

`set_cam X Y Z PITCH ROLL YAW FOV` in `lib.sh` takes angles in radians, and yaw runs counter-clockwise from +y. It creates one camera per game session (`CREATE_CAMERA_WITH_PARAMS "DEFAULT_SCRIPTED_CAMERA"`) and keeps its handle in `$(run_dir)/cam.handle`. Later calls only move that camera (`SET_CAM_COORD`, `SET_CAM_ROT`, `SET_CAM_FOV`, `SET_CAM_ACTIVE`) as long as `DOES_CAM_EXIST` says it is still there. Then it renders script cameras (`RENDER_SCRIPT_CAMS` 1). Finally it reads the rendered camera back (`final_cam`) for up to 5 s, and fails unless it matches within 0.02.

Why it works this way:
- **The title has a limited number of camera slots, and only a restart frees them.** An earlier version created a new camera on every call and never destroyed any. After a few dozen placements, creating returned handle -1, so no camera, and the old one kept rendering. `set_cam` now fails on a -1 handle.
- **Right after a teleport, the old camera can still be the one drawn for a few frames**, hence the read-back retries.
- **Straight down (pitch -π/2) reads back with roll and yaw swapped**, which fails the check. Use a pitch of -1.50 for "straight down".

### Pictures

There are three ways to get one, and they differ:
- **In-game screenshot** (`Game::shot`, `game_shot`): touching `frames/go` saves the next present as `frames/frame-N.png`. The `sanity` picture, `blue_cast` and the state checks use it.
- **In-game clip** (`Game::clip`, `Game::clips`): writing a count to `frames/clip` saves that many consecutive presents. The count is 60 when the file is empty. The frames are copied as `NN.png`. This capture doesn't depend on what covers the window. The motion measure and the baseline use it.
- **Screen capture burst** (`Game::burst`): `screencapture -R` of the game window's picture rect, `gap` seconds apart. This captures whatever is on screen there, including windows covering the game. `flicker`, `spikes`, `region_stability`, `vertical_bar`, `light_switch` and `close_up` use it, so keep the game window uncovered during a run.

The checks scale every picture to 640x360 by area average, so captures of any size compare alike.

## Measures

The test kinds, each briefly (the `spots.toml` header has the fields):
- `sanity`: sets its own status. It fails on any of these:
	- The in-game picture is black or flat (mean ≤ 15 or spread ≤ 8).
	- The renderer log's last frame summary has `gpu_errors`, `refused` or `dropped` other than 0.
	- fps is below `min_fps`.
	- The motion measure is above `max_moving`.

	Its value is fps. `min` and `max` don't apply to it.
- `flicker`: 20 frames 0.1 s apart. The mean frame-to-frame change in the region, divided by its brightness.
- `spikes`: 40 frames 0.1 s apart. The pixels per frame that jump for one frame and come back (A, B, A with steps over 40 and A to A under 20). It writes `heat.png`: yellow pixels did it once, red more than once.
- `region_stability`: a shot every `every` s for `seconds`. The largest distance of the region's mean colour from its median: a surface that comes and goes.
- `vertical_bar`: straight vertical edges. A column counts when at least half its rows step by more than 36 (summed RGB, 2 px on either side). Neighbouring columns form one edge, so a bar gives 2. It takes the frame with the fewest edges out of 3.
- `blue_cast`: mean blue minus mean red in the region.
- `water_probe`: the trainer's `water` at each point needs waves, and a height within [`min_height`, `max_height`]. The value is the number of points that fail.
- `misses`: the trainer's `misses`: the title-memory pages that shaders read as zeros over 5 s.
- `light_switch`:
	1. Brightness in photo mode.
	2. Out of photo mode, the place and camera again.
	3. Press `key` and wait `wait` s.
	4. The place and camera again, then photo mode and brightness again.

	The value is the change either way.
- `close_up`: brightness from the spot's camera, then from `near_cam` (both in photo mode), then back. The value is far minus close.

### The motion measure

It answers how much of the picture moves beyond the noise. It is part of every `sanity` check, and the baseline uses the same capture.
1. **Capture:** three in-game clips of 30 consecutive frames, 3 s apart. These are `MOTION_CLIPS`, `MOTION_FRAMES` and `MOTION_GAP` in `run.rs`. Each frame is converted to grey (luma, rounded to whole numbers).
2. **Pairs:** the absolute grey difference of two consecutive frames within one clip. There are no pairs across the gaps, so three clips give 87 pairs.
3. **Noise:** sigma = median |difference| / 0.6745, where the median comes from grouped data. Most differences are 0 or 1, so a plain median is 0. Instead, value 0 stands for [0, 0.5), value k for [k − 0.5, k + 0.5), and the median is interpolated within its step.
4. **Cut:** a pixel counts as changed in a pair when its difference exceeds the cut, which is 3 sigma of the baseline. Each sanity check also reports its own frames' sigma.
5. **Value:** the percentage of pixel-pairs that changed, over all clips. It also gives one value per clip and per pair (`motion.per_clip`, `motion.per_pair` in results.json).
6. **Heat map** (`motion.png`): each pixel's share of the pairs it changed in, from black (never) to white (every pair).

The cut comes from the baseline, not from each run's own frames, so all runs compare on one bar. With a per-run cut, it varied from run to run.

## The page's live reload

- The page is read from `xtask/src/suite/ui.html` on disk at every load. The built-in copy is only a fallback.
- A thread polls the modification times under `xtask/src/` and `xtask/Cargo.toml` every second. On a change it waits 0.5 s, runs `cargo build -p xtask --offline`, and on success re-executes itself with the same arguments (same pid). A failed build keeps the old server serving.
- `/api/status` carries `version`, built from the modification times of the server binary, `ui.html` and `spots.toml`. The page polls it (every 1 s during a run, 2 s otherwise) and reloads when it changes.
- Runs are detached. `sh` starts `suite run` in the background and exits, and the server keeps only the pid, in `<run>/pid`. Whether a run is active is checked with `kill -0`, and stopping sends `kill -9`. After a restart, the server adopts the newest run folder whose `pid` is still alive.

## Extending it

- **A spot:** add a `[[spot]]` with `id`, `name`, `tp`, `heading`, `time`, `weather`, `cam` (x y z pitch roll yaw fov), optionally `settle` (default 5), and its `[[spot.test]]` entries.
	- Find a camera by placing it with `set_cam` and reading it back with `final_cam`. A free gameplay view can be read with the trainer's `cam` and `pos`.
	- The player has to stand somewhere. Put them out of the picture, or accept them in it.
- **A test:** `id`, `kind`, `enabled`, an optional `name`, `region`, and the kind's fields. Leave out both `min` and `max` to only report the value.
	- `tp`, `heading`, `time` and `cam` on a test make it run there instead of at the spot's place. The run moves between places only when they differ.
- **A kind:**
	1. Add a match arm in `Run::test` (`run.rs`) that returns JSON with at least `value`, and `frames` as paths relative to the run folder.
	2. Put image measures in `checks.rs`, with a unit test on synthetic images.
	3. Add any new fields to `Test` in `config.rs`.
	4. Document the kind in the `spots.toml` header.

	Status from `min` / `max` is applied after the arm returns, unless the arm returns early with its own status, as `sanity` and `water_probe` do.

## Pitfalls and findings (2026-12-09)

- **A fresh launch and a long session render differently.** Several results depend on how long the game has been running:
	- **The store's lighting flicker:** about 1 % of the picture moving in a run started right after launch, and 0.07 % in two runs 5–20 minutes into another session. Earlier in the day, a session several hours old showed 1.32 %.
	- **The sidewalk darkening up close:** a gap of 10 right after launch, and 99 in the session 5–20 minutes in.
	- **The baseline asphalt:** fully sharp right after launch. In the session 5–20 minutes in, it showed a blurry low-detail texture with sharp rectangular patches, identical in two runs, so it was not still loading.

	Compare runs from like sessions, or use the page's fresh-launch option.
- **"could not get back to gameplay (state: scripted)" (fixed 2026-12-09):** after about 30 s or more in photo mode, `RENDER_SCRIPT_CAMS` 0 on its own is ignored: still scripted 10 s later. After a short stay it works. Deactivating our camera first (`SET_CAM_ACTIVE` 0) fixes it, and `leave_photo` now does that. The next `set_cam` activates the camera again.
- **`pos` gives the ped's centre,** about 1 m above the floor.
- **The camera passes through geometry.** Inside an object, the object isn't drawn: the camera sees straight through it, and its shadow stays. A camera just below a surface shows that surface from behind, or nothing.
- **Leaked cameras need a restart.** See the fixed camera section.
- **Screen capture bursts pick up covering windows.** Keep the game window uncovered during a run.
