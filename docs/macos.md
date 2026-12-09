# MacBox GDK on Apple Silicon macOS

MacBox GDK runs Xbox Series X|S (GDK) executables on Apple Silicon Macs under Rosetta 2 + patched x86_64 CrossOver Wine, translating D3D12.X directly to **Apple Metal** (`MACBOX_GPU=metal`) or via Apple's D3DMetal (`MACBOX_GPU=d3d12`).

## Setup

Run `./setup.sh` from the repository root on macOS 15+ (Apple Silicon):
1. Installs required build tools via Homebrew (`rustup`, `llvm`, `lld`, `mingw-w64`, `bison`, `flex`, `pkgconf`).
2. Installs the pinned Rust toolchain and `x86_64-pc-windows-gnullvm` target.
3. Builds x86_64 dependencies (`tools/macos/build-deps.sh`) and patched CrossOver Wine (`tools/macos/build-crossover-wine.sh`) with SDL2 controller support and the compatibility patches in `tools/macos/patches/` (virtual-memory fixes, `NtQueryDirectoryObject` restart-byte fix, skipping the WASAPI CoreAudio event timer for polling streams, following the macOS default audio output device on live device switches, and bounds-checking long DWARF symbol names in `dbghelp.dll`).
4. Extracts `D3DMetal.framework` (and `libmetalirconverter.dylib`) from Apple's Game Porting Toolkit `.dmg`.
5. Signs Wine's loader (`bin/wine` and `lib/wine/x86_64-unix/wine`) ad hoc, because MetalFX temporal upscaling needs a process with a valid code signature.
6. Builds `gdk-run.exe`.

To verify the CoreAudio timer patch, run `tools/macos/tests/coreaudio-event-timer.sh`
with MinGW-w64 installed and a default audio output device available. Set
`WINE` to test a specific CrossOver executable. Pass `--expect-unpatched` to
check the original timer counts on an unpatched CrossOver 26.3.0 runtime.

## Running a GDK Executable

`tools/macos/run.sh` defaults to `MACBOX_GPU=metal`, builds `target/metal` automatically if missing or outdated, wires `MACBOX_METAL_DLL`, `MACBOX_MSC_LIB`, `WINEDLLPATH`, and `MACBOX_METAL_CACHE`, sets Apple Silicon RDNA2/D3D12.X compatibility defaults, keeps the default Wine prefix outside the repository (`~/Library/Caches/macbox-gdk/wineprefix`), and converts POSIX `/...` paths in arguments and `MACBOX_*` variables to Wine `Z:\...` paths:

```bash
# Default (Series S profile, native Metal)
tools/macos/run.sh run --execute /path/to/your/gdk-title/your_title.exe

# Series X profile
tools/macos/run.sh run --execute /path/to/your/gdk-title/your_title.exe --console series-x
```

To rebuild the native Metal bridge manually:

```bash
sh tools/macos/metal-bridge.sh target/metal tools/macos/gnullvm-cc.sh
```

This builds `target/metal/x86_64-unix/macbox_metal.so` and `target/metal/x86_64-windows/macbox_metal.dll`. If you invoke `gdk-run.exe` directly under Wine without `tools/macos/run.sh`, set `MACBOX_GPU=metal`, `WINEDLLPATH=/path/to/target/metal`, `MACBOX_METAL_DLL=Z:\path\to\target\metal\x86_64-windows\macbox_metal.dll`, and `MACBOX_MSC_LIB=/path/to/libmetalirconverter.dylib`.

## Environment variables

Defaults are the values that apply when you start a title with `./macbox.sh`. Where a default depends on the Mac's memory, it is written as low-ram / balanced / quality, the presets `./macbox.sh` picks for up to 18 GiB, up to 28 GiB and more.

### Display and upscaling

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_GPU` | `metal` | `metal`: the native Metal backend. `d3d12`: Apple's D3DMetal. |
| `MACBOX_WINDOW_MAX` | `1280x720` / `1280x720` / `1920x1080` | Largest initial window size, `WxH`. |
| `MACBOX_FULLSCREEN` | `0` | `1`: a borderless window covering the display under the pointer at launch, or the one `MACBOX_WINDOW_SECONDARY` names. `MACBOX_WINDOW_MAX` is then ignored. The render resolution stays; upscaling and frame generation output at the display's size (`./macbox.sh --fullscreen`). |
| `MACBOX_METAL_RETINA` | `0` | `1`: draw at the screen's pixel scale on Retina displays. `0`: scale 1. |
| `MACBOX_METAL_STRETCH` | `0` | `1`: stretch the picture to the window instead of letterboxing. |
| `MACBOX_FIDELITYFX_METALFX` | `temporal` | The upscaler that stands in for the title's FidelityFX: `temporal`, `spatial` or `bilinear`. Temporal needs a signed Wine loader, which `./setup.sh` makes. Without one the bridge uses spatial and the picture shimmers. |
| `MACBOX_FIDELITYFX_SPATIAL` | `1` | `0`: run the title's own FidelityFX binaries instead of the MetalFX stand-in. They don't work yet (`DeserializeComputePipelineStateX` returns `E_NOTIMPL`). |
| `MACBOX_METALFX_SHARPNESS` | the title's | Sharpening after upscaling, `0` to `1`. Unset: the title's own value, or none. |
| `MACBOX_METALFX_FG` | `0` / `1` / `1` | `1`: MetalFX frame interpolation (macOS 15+). More frames shown, at the cost of GPU time and input latency. |
| `MACBOX_METAL_FPS_OVERLAY` | `1` | FPS, frame time, CPU and RAM in the top-left corner. `0` hides it. |
| `MACBOX_PRESENT_PLANE` | auto | The swapchain plane to show. Auto: plane 0 on Series S, otherwise the largest. |
| `MACBOX_PRESENT_COMPOSITE` | `1` | Composite the UI overlay plane over the scene. |

### Memory, textures and streaming

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_METAL_MAX_TEX_DIM` | `128` / `256` / `0` | Largest side of streamed compressed mipmapped textures; `0` = no cap. `run.sh` alone: `128` up to 18 GiB, otherwise by the GPU's working set (`256`, `512` or none). |
| `MACBOX_METAL_RT_COMPRESS` | `0` | `1`: no speculative shader-write usage on pure render targets, so Apple GPUs keep lossless render-target compression. |
| `MACBOX_METAL_LAZY_CPU_WRAPS` | `1` / `0` / `0` | `1`: give CPU-only XMem commits to Metal only when the GPU first uses them. Saves memory, can stutter while moving. |
| `MACBOX_FAULT_TRACKING` | `1` on macOS 27+, else `0` | Write-watch tracking of title memory. Off below macOS 27, where Rosetta cannot resume cross-page 32-byte AVX stores. |
| `MACBOX_UNIX_WATCH` | `1` | The Unix-side write-watch fast path. Without it, large compute passes hit GPU page faults now and then. With it, some interior scenes can come out dark on some launches. |
| `MACBOX_NMT_PAGES` | `1` | Fewer guarded pages through staged copy tracking: `count`, `copies`, `views`, `heaps` (can change the picture), `1` = `count,copies,views`, `0` guards everything. |
| `MACBOX_HOT_OPEN` | `4` | Pages found written at this many takes in a row stay unguarded and are copied at each take. `0` turns it off. |
| `MACBOX_TEXTURE_BACK` | `1` | Copy GPU-written textures of known kinds back into title memory, such as water height maps the CPU reads for physics. Also takes kinds as `<w>x<h>f<format>,...`. |
| `MACBOX_NAME_MISSED` | `0` | `1`: a 64 KiB page that shaders reach through computed addresses while no view names it, but a wrap holds, gets named from then on. Without it such reads give 0, which can make ray-traced lighting skip geometry. |
| `MACBOX_PHYSICAL_MAP_STATS` | `0` | `1`: every 5 s, a line per XMem physical section: MiB mapped now, at peak and ever, and how many 64 and 256 MiB chunks hold a mapped page. |
| `MACBOX_DSTORAGE_WORKERS` | `3` / `6` / `6` | DirectStorage read and decompression threads. |
| `MACBOX_DSTORAGE_ORDER` | `1` | Held DirectStorage reads keep their enqueue order. |
| `MACBOX_DSTORAGE_OPTIONS` | `1` | Queues created with auto-submit off wait for the title's Submit. |
| `MACBOX_BCPACK_TABLES` | bundled | Another BCPack constant tables file. |
| `MACBOX_PACKAGE_OVERLAY` | unset | A read-only folder layered in front of the virtual `G:` drive. |

### Paths and caches

All of these must be outside the repository.

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_CACHE_DIR` | `~/Library/Caches/macbox-gdk/cache` | Translated shaders. `run.sh` alone: inside the Wine prefix. |
| `MACBOX_METAL_CACHE` | `~/Library/Caches/macbox-gdk/metal-cache` | Metal pipeline archives. |
| `MACBOX_METAL_NO_CACHE` | unset | Set: no Metal disk cache. |
| `MACBOX_METAL_ARCHIVE_WRITE` | `1` | `0`: read pipeline archives but write none. `run.sh` sets `0` with the Wine of an installed CrossOver app. |
| `MACBOX_DATA_DIR` | `~/Library/Application Support/macbox-gdk/data` | Saves and persistent storage. |
| `MACBOX_GAME_DIR` | unset | Another game root. |
| `MACBOX_CONFIG` | unset | A config file. |

### Metal pipelines and compilation

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_COMPILE_ON_LOAD` | `1` | Wait for cold-start shader compiles instead of dropping early draws and dispatches. |
| `MACBOX_PREWARM_ALL` | `0` | `1`: compile every pipeline the title creates right away (`./macbox.sh --prewarm`). |
| `MACBOX_SCREEN_PASS_WAIT` | `15` | Seconds a full-screen pass may wait for its pipelines (at most 25; `0` off). |
| `MACBOX_COMPUTE_BUDGET_MS` | adaptive | How long a frame waits for a new compute pipeline. Adaptive: 500 ms in the first 300 frames, then 6 ms, or 4 ms while more than 8 are queued. A number fixes it. |
| `MACBOX_GRAPHICS_BUDGET_MS` | adaptive | The same for graphics pipelines: 500 ms, then 4 ms, or 2 ms in bursts. |
| `MACBOX_METAL_SERIAL_COMPUTE` | `0` | Compute encoder sync. `0`: concurrent, only explicit barriers. `direct`: also a barrier on direct compute pipeline switches. `pipeline`: on every compute pipeline switch. `1`: strict serial. |
| `MACBOX_METAL_WAVE_PLAN` | `1` | The per-resource compute barrier planner. |
| `MACBOX_METAL_RES_BARRIER` | `1` | Resource-scoped barriers instead of global ones where safe. |
| `MACBOX_METAL_TBDR_PIPELINE` | `1` | Pipelined tile-based render passes. |
| `MACBOX_METAL_MERGE_PASSES` | `1` | Merge consecutive compatible render passes. |
| `MACBOX_METAL_DIRECT_INDIRECT_COMPUTE` | `1` | Dispatch single-record uncounted indirect compute directly. `2`: also split with a fence after writes. `0` off. |
| `MACBOX_METAL_AMORTIZE_VIEW_PRUNE` | `1` | Sweep a large placed-texture descriptor cache shard again only after it grows. |
| `MACBOX_METAL_CLEAN_VERIFY` | `1` | Check zero texture pages against zero bytes before hashing, and skip upload planning for unchanged views. `alternate` switches it off and on in 30 s blocks for comparison. |
| `MACBOX_METAL_SHADOW_REFRESH` | `spans` | Copy the shadow buffers of typed views Metal cannot use directly (RGB32, unaligned) from title memory again before each submission, so per-frame data read through them does not freeze. `spans` batches nearby shadows into one read; `1` copies each; `0` off. |
| `MACBOX_METAL_PER_CB_RESIDENCY` | `0` | `1`: attach the residency set to each command buffer instead of the queue. |
| `MACBOX_METAL_FAST_IR` | `nan` | Metal Shader Converter checks. `nan`: sampled NaNs become 0, hardware bounds checks stay. `1`: drop loop-yield and redundant bounds checks. Also `0`, `2`, `3`. |
| `MACBOX_METAL_BOUNDS_SHADERS` | unset | Compute shaders (16-digit hashes, or `*` for all) that keep the converter's bounds checks at any `MACBOX_METAL_FAST_IR` level, for programs that read past a buffer's end. |
| `MACBOX_METAL_HW_RT` | `0` | `1`: build acceleration structures with Metal hardware ray tracing (experimental). |
| `MACBOX_METAL_HW_RT_SHADERS` | `0` | `1` (with `MACBOX_METAL_HW_RT=1`): eligible ray-tracing shader sites use hardware `RayQuery`. |
| `MACBOX_METAL_HW_RT_ALL` | `0` | `1`: all ray-tracing sites use opaque hardware `RayQuery` (heavier on the GPU). |
| `MACBOX_BVH_BUILDER` | `1` | Run the title's ray-tracing BVH builder. |

### Shader translation

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_SHADER_REPLACE` | built-in set | Hand-written shaders for some title programs instead of their translation: `crates/gdk-gpu/shaders/replace/<hash>.<stage>.hlsl`, compiled at build time with the helper DXC (`run.sh` builds it from D3DMetal's `libdxcompiler.dylib`). A folder: its `<hash>.<stage>.dxil` files instead, with bindings a subset of the translation's. `0` turns replacements off. |
| `MACBOX_SKIP_PIPELINES` | unset | Leave out pipelines that use these shaders (16-digit hashes), e.g. to drop an effect that renders wrongly. A workaround, not a fix. |
| `MACBOX_PAIRED_WAVES` | `0` | `1`: wave64 compute runs console lanes n and n+32 together in one 32-lane Apple SIMD group. |
| `MACBOX_PAIRED_FIRST` | `0` | `1` (with `MACBOX_PAIRED_WAVES=1`): try exact pairing first, half-local reads only as fallback. Removes 4-row bands at edges; costs GPU time (frame GPU time ~30 to ~49 ms on a 24 GB M5 Pro). |
| `MACBOX_HALVES_LOCAL` | `1` | Wave64 programs that read across 32-lane halves may run each half as its own wave. |
| `MACBOX_HALVES_ORDER` | `1` | Group barriers where a wave64 program loads a UAV after another lane's store. |
| `MACBOX_HALVES_EXCHANGE` / `MACBOX_HALVES_WALK` | `1` | Hand lane reads across halves over through group-shared memory, and walk the skips around them. |
| `MACBOX_HALVES_LDS_ORDER` / `MACBOX_HALVES_SHARED_LDS` | `1` | One-wave64 groups share LDS between their halves, with barriers where they order it. |
| `MACBOX_WALK_PARTIAL` | unset | `auto`, `all` or shader hashes: open partial walks for cross-lane reads when a full exact walk fails. |
| `MACBOX_FAST_MATH` | `1` | Leave out min/max/multiply fix-ups that a known operand makes unnecessary. |
| `MACBOX_FAST_FLUSH` | `1` | Skip flushing values that cannot be denormals. |
| `MACBOX_SHADER_CLEAN` | `1` | IR cleanup passes. |
| `MACBOX_F16_HOST` | `1` | 16-bit float results go through the host's conversion. |
| `MACBOX_EARLY_DEPTH` | `1` | Pixel programs that ask for the depth test first get the early depth-stencil flag. |
| `MACBOX_UAV_SIZE_LEVEL0` | `1` | Size queries on writable images ask for mip level 0. |
| `MACBOX_CODE_TABLE_LOADS` | `1` | Buffer loads through a descriptor around the code's constant table read the table. |
| `MACBOX_SHADER_LOOP_LIMIT` | `16384` | Passes a translated loop may make before it stops. |
| `MACBOX_TRANSLATE_CLZERO` | auto | Rewrite AMD `clzero` clear loops at load time. Auto: on hosts without `CLZERO`, which includes Rosetta. |
| `MACBOX_REWRITE_TRAPS` | `1` | Rewrite each trapped AMD-only instruction (`monitorx`, `mwaitx`, `rdpru`, single `clwb`, `insertq`) at its first trap. `0` keeps emulating it. |

### Input and audio

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_KEYMAP` | `pc` | `pc`: WASD and mouse binds. Anything else: the raw gamepad mapping. |
| `MACBOX_MOUSE_PAD` | `1` | Mouse look on the right stick. Click the window to capture the cursor; `Esc` or `F8` releases. Left button RT, right button LT, scroll LB/RB. |
| `MACBOX_MOUSE_SENS` | `1.0` | Mouse look sensitivity multiplier, `0.1` to `8`. |
| `MACBOX_MOUSE_DEADZONE` | `0.16` | Right-stick deadzone compensation for mouse look, `0` to `0.45`. |
| `MACBOX_STEER_RAMP` | `1` | Ramp analog steering on `A`/`D` for driving. |
| `MACBOX_INPUT_LATCH` | `1` | Presses and releases between two polls show in the next one. |
| `MACBOX_INPUT_REFOCUS` | `1` | Keys still down when the window gets focus back wait for their release. |
| `MACBOX_PAD_RUMBLE` | `0` | `1`: pass the title's rumble on to the controller. |
| `MACBOX_PROMPTS` | `auto` | Button pictures: `auto` shows PlayStation symbols when a DualSense is connected at start, `playstation`, `xbox`, or `keys` for keyboard keys. Only for title builds the prompt hook knows. |
| `MACBOX_KEYS` | unset | Timed key presses, `<sec>:<Key>[:<hold_sec>],...`, e.g. `16:Enter:0.4`. |
| `MACBOX_KEYS_FILE` | unset | Held keys read from a file every 16 ms, separated by spaces or commas, e.g. `W L`. Empty or remove the file to release them. Works without window focus. |
| `MACBOX_AUDIO_FOLLOW_DEFAULT` | `1` | Follow macOS default output device changes. `0` pins the device found at start. |

### Debugging

| Variable | Default | What it does |
|---|---|---|
| `MACBOX_LOG` | `info` | Log level: `off`, `error`, `warn`, `info`, `debug`, `trace`. |
| `MACBOX_METAL_STATS` | `0` | Metal profiler. `1`: counters, `2`: GPU pass timings, `3`: per-pipeline compute timing. A `metal frame summary` line with frame time percentiles is logged at any level. |
| `MACBOX_METAL_FRAME_TRACE` | `0` | `1`: log per-present CPU work, pending pipeline requests and archive counters. |
| `MACBOX_METAL_ENCODER_ERRORS` | `0` | `1`: Name the GPU work behind a failed command buffer (for example a GPU address fault). Command buffers report each encoder's execution status, and encoders are labelled `f<frame> cb<serial>[.<part>] <c\|r\|b>#<index> words <first>-<last> draws\|dispatches <n> pipes <switches> first <id>/<handle> [<names>]`, where `<names>` are the entry points of that pipeline's programs, `+` between them, as each shader container's `PSV0` part records them (`?` for one without); a render pass adds `<width>x<height>`, the MTLPixelFormat number of each colour (`c0=`), depth (`d=`) and stencil (`s=`) attachment, and `merged <n>`. The pipeline id is the low 32 bits of an FNV-1a hash of its programs (as `MACBOX_METAL_STATS=3` prints for compute pipelines), so it stays the same across runs; whatever this setting, the log has a line `pipeline <id> = <names> (container <hashes>)` for the first Metal pipeline with each id, the hashes those of `shader translated` lines, which also carry `name=<entry point>`. After the usual `command buffer <serial> failed` line, which always gives the frame, each encoder gets a line `command buffer <serial>: encoder <i>/<n> <Faulted\|Affected\|Pending\|Completed\|Unknown>: <label>`. Off by default: the status reporting costs GPU time and the labels CPU time per encoder |
| `MACBOX_DIAGNOSTICS` | `0` | `1`: `run.sh` builds with the `diagnostics` Cargo feature. |
| `MACBOX_CAPTURE` | unset | Diagnostics builds: save half-size PNGs of presented frames to this folder (outside the repo). On Metal, an empty `go` file there asks for another screenshot. |
| `MACBOX_AB_FILE` | unset | Switch a supported renderer A/B setting while the game runs: launch with e.g. `MACBOX_AB=METAL_WAVE_PLAN=0:10`, then write `A` or `B` to the file. |
| `MACBOX_REFUSED_DUMP` | unset | Write each shader that does not translate to `<dir>/<hash>.dxbc`, for `tools/macos/run.sh translate <dir>`. `MACBOX_REFUSED_DUMP_ALL=1` writes every shader. Game data: never commit or share. |
| `MACBOX_TITLE_ARGV` | `0` | `1`: the title's `argv` is its exe plus the arguments after `--`, not MacBox's own command line. |
| `MTL_CAPTURE_ENABLED` | unset | `1`: allow Xcode Metal frame capture (Debug, Attach to Process). |

## Presets

`./macbox.sh` picks one by memory; `--preset` chooses another.

| Preset | Console | Window | Max texture side | Frame generation | Other |
|---|---|---|---|---|---|
| `low-ram` (up to 18 GiB) | Series S | 1280x720 | 128 | off | lazy CPU wraps, tighter heaps, 3 DirectStorage and pipeline workers |
| `balanced` (up to 28 GiB) | Series S | 1280x720 | 256 | on | |
| `quality` (more) | Series X | 1920x1080 | no cap | on | |
| `bench` | Series S | 1280x720 | 256 | off | `MACBOX_METAL_STATS=2`, `MACBOX_LOG=info` |

All presets turn Retina, render-target compression, hardware ray tracing and paired waves off.

## Controllers & Keyboard/Mouse

Wine is built with SDL2 (`tools/macos/build-deps.sh`). Xbox controllers work out of the box via XInput, and PlayStation 5 DualSense / DualSense Edge controllers work out of the box over USB and Bluetooth via direct HID input (`Cross` = A, `Circle` = B, `Square` = X, `Triangle` = Y, `L1`/`R1` = LB/RB, `L2`/`R2` = LT/RT, `L3`/`R3` = LS/RS, `Options` = Menu, `Create` or Touchpad click = View). `tools/macos/run.sh` turns rumble off (`MACBOX_PAD_RUMBLE=0`); set `MACBOX_PAD_RUMBLE=1` to keep it. For DualShock 4 controllers, if HID input conflicts with SDL2, disable hidraw in the Wine prefix registry (`HKLM\System\CurrentControlSet\Services\WineBus` → `DisableHidraw = 1`).

A Wine built without SDL2 (on macOS, only the IOHID bus) lists a DualSense as a plain HID gamepad, and XInput then has no pad. MacBox reads DualSense and DualSense Edge pads through HID itself in that case: an XInput slot with no pad takes the next such pad (cross A, circle B, square X, triangle Y, options Menu, create and the touchpad View; no rumble).

When no physical controller is connected, keyboard + mouse drive a virtual Xbox gamepad:
- **Left stick:** `W` / `A` / `S` / `D`
- **Right stick (camera/aim):** Click inside the game window to capture & hide the cursor for native relative mouse-look (`Esc`, `F8`, or losing focus releases), or `I` / `J` / `K` / `L`
- **Triggers:** `Right Click` / `Z` (LT), `Left Click` / `C` (RT)
- **Shoulders:** `Scroll Up` / `Q` (LB), `Scroll Down` / `E` (RB)
- **Buttons:** `Space` / `Enter` (A), `Esc` / `Backspace` (B), `X` (X), `Y` (Y), `F` / `H` (LS / RS), `Tab` (Menu), `V` (View), Arrow keys (D-pad)

## Game Test Suite

`cargo xtask suite ui` serves a local page that drives the running game to fixed spots and measures known rendering bugs there; see [suite.md](suite.md).

## Missing System Functions

`cargo xtask names [--runs N] [--dry-run] [--out FILE] [--wait SECS]` lists the system functions the game asked for that MacBox does not implement yet, as Markdown:
- It reads `renderer.log` in the newest N run folders under `$GAME_OUT/runs` (default 10). It picks up unbound imports (`missing dll!symbol`), `unimplemented import called`, `GetProcAddress: not implemented` and by ordinal, `runtime method not implemented`, `runtime API area not implemented`, `... is missing from the host ...`, and other warnings that say `not implemented`, `unimplemented` or `unknown interface`.
- Each name not yet in `~/Library/Caches/macbox-gdk/fm-names.json` goes to Apple's on-device model (`fm respond` with a structured-output schema, six names per call). The model guesses an area, a one-sentence purpose, a priority and its confidence. The list is grouped by area and sorted by priority, then by how often the name was logged. Every model field is marked as a guess.
- `fm` shares the Neural Engine with the game's upscaler, so it only runs while holding Sommelier's run lock (`$SOMMELIER_RUNS/.lock`, by default `~/projects/swarm/sommelier-runs/.lock`, label `fm-names`). It also waits while the game is running. After `--wait` seconds (default 1800) it gives up and prints the names without guesses.
- If `fm` is missing or fails (license not agreed, quota), the names are listed unclassified with the reason. Answers that do not parse are counted in the output.
- `--dry-run` lists the names and the prompts without calling `fm`.

## Running Tests Under Wine

```bash
# Host-native unit tests and static asset/compliance policy
cargo test --workspace
cargo xtask policy

# Synthetic Metal GPU backend tests under Wine
tools/macos/test-metal.sh
```

The Metal test runner requires the local bridge, Wine, a shader compiler and Apple's Metal Shader Converter. It checks the full test count and reports missing hardware cases as failures. Set `WINE` for a custom Wine build; its `lib/wine/x86_64-unix/wine` loader must have a valid code signature (an ad hoc one, `codesign -f -s -`, is enough), or the runner stops. For a separately installed toolkit, set `DXC_LIB` and `MACBOX_MSC_LIB` to its compiler and converter libraries.

To check Wine's NT object-directory enumeration under Rosetta, run the synthetic probe:

```bash
tools/macos/tests/query-directory.sh
```

The probe checks continuation, end-of-directory, and restart when the Windows x64 caller leaves a nonzero padding byte next to the restart flag.
