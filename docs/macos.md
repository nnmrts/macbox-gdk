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

## Key Environment Variables

| Variable | Effect |
|---|---|
| `MACBOX_GPU=metal` | Use the native Metal backend (`tools/macos/run.sh` default; set `d3d12` for D3DMetal) |
| `MACBOX_BCPACK_TABLES=<file>` | Optional override path for BCPack constant tables (defaults to bundled format tables) |
| `MACBOX_CACHE_DIR=<dir>` | Override shader/pipeline cache directory (must be outside this repository) |
| `MACBOX_SKIP_PIPELINES=<hash,...>` | Leave out pipelines that use these shaders (16-digit hashes), e.g. to drop an effect that renders wrongly. A workaround, not a fix |
| `MACBOX_SHADER_REPLACE=<dir>` | Hand-written shaders for some title programs instead of their translation. By default the built-in set, `crates/gdk-gpu/shaders/replace/<hash>.<stage>.hlsl`, compiled at build time with the helper DXC (`run.sh` builds it from D3DMetal's `libdxcompiler.dylib`; without it the build has no built-in set). With a folder: its `<hash>.<stage>.dxil` files instead (16-digit hash as in `shader translated` lines, stage `compute`, `pixel`, `vertex` or `mesh`), DXIL containers without a root signature. Bindings must be a subset of the translation's (same user data, heap indices and root views). `0` turns replacements off. Logs `shader replaced` per program |
| `MACBOX_NAME_MISSED=1` | Metal: a 64 KiB page of title memory that shaders reach through computed addresses (BVH walks, pointers) while no view names it, but a wrap holds, is named from then on, that page alone. Without it such reads give 0, which can make ray-traced lighting skip geometry and flicker from launch to launch. Logs `MACBOX_NAME_MISSED: named a page shaders missed`. The diagnostics trainer's `misses [reset]` lists missed pages either way. Off when unset |
| `MACBOX_DATA_DIR=<dir>` | Override persistent save-data directory (must be outside this repository) |
| `MACBOX_FAULT_TRACKING=0\|1` | Write-watch page tracking (`tools/macos/run.sh` defaults to `1` on macOS 27+ and `0` on macOS 26.x, where Rosetta cannot resume cross-page 32-byte AVX stores) |
| `MACBOX_NMT_PAGES=<rules>` | Fewer guarded pages via staged copy tracking: `count`, `copies`, `views`, `heaps` (picture risk), or `1` = `count,copies,views`. `tools/macos/run.sh` defaults to `1` with fault tracking on (macOS 27+) and the Metal backend; `0`/`off` guards everything as before |
| `MACBOX_FIDELITYFX_SPATIAL=0` | Disable the native MetalFX stand-in and run the title's own FidelityFX binaries (`DeserializeComputePipelineStateX` currently returns `E_NOTIMPL`; use `MACBOX_FIDELITYFX_METALFX` to choose the upscaler mode) |
| `MACBOX_FIDELITYFX_METALFX=temporal\|spatial\|bilinear` | Select the MetalFX upscaler backend (`temporal` default: `MTLFXTemporalScaler` with Halton jitter; `spatial`: `MTLFXSpatialScaler`; `bilinear`: compute fallback). Temporal needs Wine's loader to have a valid code signature, which `setup.sh` gives it. Without one the bridge uses the spatial scaler and says why, but the title still jitters its frames for temporal, so the image shimmers until `./setup.sh` is run or `spatial` is set |
| `MACBOX_METALFX_SHARPNESS=<0..1>` | Optional perceptual RCAS post-upscale sharpening strength (default `0`, or title-requested sharpness when non-zero) |
| `MACBOX_METAL_STRETCH=1` | Stretch presented frame to fill the drawable instead of aspect-preserving letterboxing |
| `MACBOX_METAL_RETINA=0` | Keep the Metal layer at scale 1 instead of the window's screen scale (by default the drawable matches the window's pixels on Retina displays, so the picture is not upscaled again by the system) |
| `MACBOX_COMPUTE_BUDGET_MS=<ms>` | Live-gameplay per-frame wait budget for newly compiled compute pipelines (adaptive default: `100` ms on first use when `<= 8` pipelines are queued, dropping to `20` ms during bursts or on repeat frames; setting this fixes an exact budget) |
| `MACBOX_GRAPHICS_BUDGET_MS=<ms>` | Live-gameplay per-frame wait budget for newly compiled graphics pipelines (adaptive default: `80` ms on first use when `<= 8` pipelines are queued, dropping to `12` ms during bursts or on repeat frames; setting this fixes an exact budget) |
| `MACBOX_WINDOW_MAX=<WxH>` | Maximum initial window size (e.g. `1280x720`) |
| `MACBOX_FULLSCREEN=1` | Show the title in a borderless window covering the whole display (the one under the pointer at launch, or the one `MACBOX_WINDOW_SECONDARY` names); moved to another display, it covers that one. `MACBOX_WINDOW_MAX` is then ignored. The title's render resolution is unchanged; upscaling and frame generation output at the display's size (`./macbox.sh --fullscreen`) |
| `MACBOX_PRESENT_PLANE=<n>` | Override presented swapchain plane index (Series S multi-plane defaults to plane `0`) |
| `MACBOX_PRESENT_COMPOSITE=0\|1` | Force overlay plane compositing off or on (Series S defaults to `1`) |
| `MACBOX_SCREEN_PASS_WAIT=<sec>` | Wait budget in seconds for full-screen pipelines (default `15`, `0` disables) |
| `MACBOX_BVH_BUILDER=0\|1` | Toggle ray-tracing BVH builder execution (`tools/macos/run.sh` defaults to `1`) |
| `MACBOX_TITLE_ARGV=1` | Give the title `argv` = its exe plus the arguments after `--`, in place of MacBox's own command line |
| `MACBOX_PACKAGE_OVERLAY=<dir>` | Opt-in read-only overlay directory layered in front of virtual `G:` drive |
| `MACBOX_METAL_STATS=1\|2\|3` | Hardware Metal profiler (`1`: counters, `2`: GPU pass timings, `3`: per-pipeline compute timing). At any level, a `metal frame times` line every 5 s lists each frame's present-to-present time in ms; the `metal frame summary` line always carries their p50/p95/p99, maximum and count over 100 ms |
| `MACBOX_METAL_FRAME_TRACE=1` | Log per-present CPU work, pending pipeline requests, and cumulative Metal archive counters |
| `MACBOX_METAL_AMORTIZE_VIEW_PRUNE=1` | Sweep a large placed-texture descriptor cache shard again only after it grows. Frame summaries with Metal stats report the sweep count and combined CPU milliseconds spent sweeping per rendered frame. Off by default. |
| `MACBOX_METAL_CLEAN_VERIFY=1\|alternate` | Check previously zero texture pages against zero bytes before computing their hash, and skip upload planning after unchanged rechecks of fully initialized views. `alternate` repeats 30-second off/on/on/off blocks from the first presentation. A summary with `fast_verify_frames` between zero and `verify_frames` spans a transition. |
| `MACBOX_METAL_FPS_OVERLAY=0` | Disable the Metal present FPS HUD overlay |
| `MACBOX_METAL_CACHE=<dir>` | Override sharded `MTLBinaryArchive` cache directory |
| `MACBOX_METAL_ARCHIVE_WRITE=0\\|1` | Read existing pipeline archives without writing new ones (`0`), or allow writes (`1`). `tools/macos/run.sh` defaults to `0` with Wine from an installed CrossOver app bundle. Metal IR caching stays enabled. |
| `MACBOX_METAL_NO_CACHE=1` | Disable the MacBox Metal disk cache |
| `MACBOX_METAL_SERIAL_COMPUTE=0\|direct\|pipeline\|1` | Compute encoder sync mode (default `0`: concurrent, only explicit barriers; `direct`: also a barrier on direct compute pipeline switches; `pipeline`: on every compute pipeline switch; `1`: strict serial) |
| `MACBOX_METAL_PER_CB_RESIDENCY=0` | Attach `MTLResidencySet` to `MTLCommandQueue` instead of per command buffer via `useResidencySet:` (default per-CB) |
| `MACBOX_PHYSICAL_MAP_STATS=0\|1` | `1`: log a `physical section mapping` line per XMem physical-page section every 5 s while the title maps pages: MiB mapped now, peak and ever mapped, and how many 64 MiB and 256 MiB chunks hold a mapped page now and at peak (default `0`). |
| `MACBOX_METAL_RT_COMPRESS=1` | Omit speculative `MTLTextureUsageShaderWrite` on pure render targets so Apple7–9 GPUs retain lossless TBDR render-target compression |
| `MACBOX_METAL_FAST_IR=nan\|0\|1\|2\|3` | Metal Shader Converter instrumentation level (`tools/macos/run.sh` defaults to `nan`: sanitizes sampled NaNs to zero and keeps the hardware bounds checks; `1` drops loop-yield and redundant bounds checks while keeping LOD clamps, position invariance and coherent views) |
| `MACBOX_METAL_BOUNDS_SHADERS=<hash>[,<hash>...]\|*` | Compute shaders (the first 16 hex digits of the BLAKE3 hash of the title's shader container) that keep the converter's bounds checks at any `MACBOX_METAL_FAST_IR` level, for programs that read past a buffer's end and need D3D12's zeros there; `*` = every compute shader |
| `MACBOX_TRANSLATE_CLZERO=0\|1` | Toggle PE load-time translation of AMD `clzero` clear loops on hosts without `CLZERO` (auto-enabled on Rosetta / non-AMD hosts) |
| `MACBOX_REWRITE_TRAPS=0` | Keep emulating trapped AMD-only instructions instead of rewriting each site at its first trap (`monitorx`, `mwaitx`, `rdpru`, single `clwb`, `insertq`; default on) |
| `MACBOX_FAST_MATH=0\|1` | Toggle fast-math lowering in `gdk-shader` (`tools/macos/run.sh` defaults to `1`) |
| `MACBOX_FAST_FLUSH=0\|1` | Skip redundant 32-bit denormal flushes in `gdk-shader` (`tools/macos/run.sh` defaults to `1`) |
| `MACBOX_SHADER_CLEAN=0\|1` | Toggle IR cleanup passes in `gdk-shader` (`tools/macos/run.sh` defaults to `1`) |
| `MACBOX_UAV_SIZE_LEVEL0=0\|1` | Query mip level 0 for writable image dimensions on Metal (`tools/macos/run.sh` defaults to `1`) |
| `MACBOX_AUDIO_FOLLOW_DEFAULT=0` | Pin CoreAudio render streams to the startup `AudioDeviceID` (`kAudioUnitSubType_HALOutput`) instead of following macOS default output changes (`kAudioUnitSubType_DefaultOutput`) |
| `MACBOX_WALK_PARTIAL=auto\|all\|<hashes>` | Opt-in partial wave64 walk opening for cross-lane reads when a full exact walk fails |
| `MACBOX_TEXTURE_BACK=0\|1` | Copy GPU-written water height/displacement textures back to CPU memory so water physics works (`tools/macos/run.sh` defaults to `1`) |
| `MACBOX_MOUSE_PAD=0\|1` | Native AppKit mouse-to-gamepad look (`Click window` to capture & hide cursor, `LMB` = RT, `RMB` = LT, `Scroll` = LB/RB, `Esc` / `F8` releases; default `1`) |
| `MACBOX_MOUSE_SENS=<float>` | Mouse-to-right-stick sensitivity per delta unit (default `0.025`, range `0.001`–`1.0`) |
| `MACBOX_KEYS=<spec>` | Timed key presses (`<sec>:<Key>[:<hold_sec>],...`, e.g. `16:Enter:0.4`) |
| `MACBOX_KEYS_FILE=<path>` | Live GameInput state from a local file, polled every 16 ms. Write the held keys separated by spaces or commas, e.g. `W L` to move and turn. Empty or remove the file to release all inputs. Uses the keyboard-to-gamepad mappings below and works without window focus. |
| `MACBOX_LOG=<level>` | Log verbosity (`warn`, `info`, `debug`) |
| `MACBOX_DIAGNOSTICS=1` | Build `tools/macos/run.sh` with the `diagnostics` Cargo feature |
| `MACBOX_CAPTURE=<dir>` | Save half-size PNGs of presented frames in a diagnostics build. Use a directory outside the repo. On Metal, create an empty `go` file in the directory to request another screenshot while the game runs. |
| `MACBOX_AB_FILE=<path>` | Select a supported renderer A/B setting while the game runs. For example, launch with `MACBOX_AB=METAL_WAVE_PLAN=0:10` and write `A` for the default or `B` to disable the planner. The file replaces the automatic timer. New command lists use the selected setting. |

## More environment variables

Variables not in the table above. "preset" means `./macbox.sh` picks the value by memory. `tools/macos/run.sh` has the real defaults if this table and it disagree.

### Display, Presentation & Upscaling
| Variable | Values | Default | Description |
|---|---|---|---|
| `MACBOX_METALFX_FG` | `0`, `1` | preset | MetalFX Frame Interpolation (`MTLFXFrameInterpolator`, macOS 15+). |
| `MACBOX_METAL_FPS_OVERLAY` / `MACBOX_FPS_HUD` | `0`, `1` | `1` | Toggle top-left FPS / frame-time / CPU / RAM / `Compiling N` HUD overlay. |

### Memory, Textures, Caches & Streaming
| Variable | Values | Default | Description |
|---|---|---|---|
| `MACBOX_METAL_MAX_TEX_DIM` | `0`, `128`, `256`, `512`, `1024` | preset | Cap max dimension of streamed compressed mipmapped textures (`0` = uncapped). |
| `MACBOX_METAL_LAZY_CPU_WRAPS` | `0`, `1` | `0` | `1` defers Metal wiring of CPU-only XMem commits until GPU access (can add traversal stutters). |
| `MACBOX_UNIX_WATCH` | `0`, `1` | `0` | Unix-side `SIGSEGV` + direct `mprotect` write-watch fast path (can leave some interior scenes dark on some launches; slightly faster outdoors). |
| `MACBOX_HOT_OPEN` | `0`, `2`..`64` | `2` | Leave hot repeatedly-written pages unguarded temporarily to cut fault overhead. |
| `MACBOX_DSTORAGE_WORKERS` | integer | `6` | Async DirectStorage I/O & decompression worker threads. |
| `MACBOX_DSTORAGE_ORDER` / `MACBOX_DSTORAGE_OPTIONS` | `0`, `1` | `1` | Preserve DirectStorage enqueue order and queue submission options. |
| `MACBOX_DATA_DIR` / `MACBOX_GAME_DIR` / `MACBOX_CONFIG` | path | external | Override runtime save/data dir, game root, or config file (must be outside repo). |

### Metal Pipeline, Barriers, Compilation & Hardware RT
| Variable | Values | Default | Description |
|---|---|---|---|
| `MACBOX_COMPILE_ON_LOAD` | `0`, `1` | `1` | Wait up to 4 s per needed pipeline on cold start so early init dispatches are not dropped. |
| `MACBOX_PREWARM_ALL` | `0`, `1` | `0` | Queue every created pipeline for background compilation at creation time. |
| `MACBOX_METAL_WAVE_PLAN` | `0`, `1` | `1` | Per-resource `ComputeWave` compute barrier planner. |
| `MACBOX_METAL_RES_BARRIER` | `0`, `1` | `1` | Resource-scoped Metal barriers instead of global barriers where safe. |
| `MACBOX_METAL_TBDR_PIPELINE` | `0`, `1` | `1` | Pipeline TBDR render passes on Apple Silicon. |
| `MACBOX_METAL_MERGE_PASSES` | `0`, `1` | `1` | Merge consecutive compatible render passes. |
| `MACBOX_METAL_DIRECT_INDIRECT_COMPUTE` | `0`, `1`, `2` | `1` | Direct dispatch for single-record uncounted indirect compute. |
| `MACBOX_METAL_HW_RT` | `0`, `1` | `0` | Experimental Metal hardware BLAS/TLAS acceleration structure builder. |
| `MACBOX_METAL_HW_RT_SHADERS` | `0`, `1` | `0` | Route eligible RT shader sites to Metal hardware `RayQuery` (requires `MACBOX_METAL_HW_RT=1`). |
| `MACBOX_METAL_HW_RT_ALL` | `0`, `1` | `0` | Lower all RT sites to opaque hardware `RayQuery` (experimental; heavier GPU cost). |

### Shader Translation & Wave64 Lowering
| Variable | Values | Default | Description |
|---|---|---|---|
| `MACBOX_PAIRED_WAVES` | `0`, `1` | `0` (presets) / `1` (`run.sh`) | Paired wave64-to-SIMD32 compute lowering (`0` = `--no-paired-waves`). |
| `MACBOX_HALVES_ORDER` | `0`, `1` | `1` | Order wave64 UAV loads across 32-lane halves (reduces 1-frame geometry popping). |
| `MACBOX_HALVES_EXCHANGE` / `MACBOX_HALVES_WALK` | `0`, `1` | `1` | Cross-half lane exchange through threadgroup memory and uniform skip walking. |
| `MACBOX_HALVES_LDS_ORDER` / `MACBOX_HALVES_SHARED_LDS` | `0`, `1` | `1` | Ordering barriers for shared LDS in 1-wave64 groups. |
| `MACBOX_HALVES_LOCAL` | `0`, `1` | `1` | Allow half-local wave reads when cross-half exchange is not applicable. |
| `MACBOX_PAIRED_FIRST` | `0`, `1` | `0` | With `MACBOX_PAIRED_WAVES=1` and `MACBOX_HALVES_LOCAL=1`: translate each program without half-local reads first (exact pairing), half-local reads only as the fallback. Removes 4-row bands at edges from 8x8-tile wave reductions; costs GPU time (measured: frame GPU time ~30 ms to ~49 ms on a 24 GB M5 Pro). |
| `MACBOX_FAST_MATH` / `MACBOX_FAST_FLUSH` / `MACBOX_F16_HOST` / `MACBOX_EARLY_DEPTH` / `MACBOX_SHADER_CLEAN` | `0`, `1` | `1` | Shader IR cleanup, fast-math, flush-to-zero, native FP16, and early depth-stencil flags. |
| `MACBOX_UAV_SIZE_LEVEL0` / `MACBOX_CODE_TABLE_LOADS` | `0`, `1` | `1` | Level-0 UAV size queries and code-table load handling. |
| `MACBOX_SHADER_LOOP_LIMIT` | integer | default | Override translated shader loop iteration guard limit. |

### Input (Keyboard, Mouse & Gamepad)
| Variable | Values | Default | Description |
|---|---|---|---|
| `MACBOX_KEYMAP` | `pc`, `legacy` | `pc` | `pc` enables native PC gaming WASD/mouse binds; `legacy` uses raw gamepad mapping. |
| `MACBOX_MOUSE_DEADZONE` | float | `0.16` | Right-stick deadzone compensation for mouse look. |
| `MACBOX_STEER_RAMP` | `0`, `1` | `1` | Smooth analog steering ramp on `A`/`D` for driving. |
| `MACBOX_INPUT_LATCH` / `MACBOX_INPUT_REFOCUS` | `0`, `1` | `1` | Latch fast key taps between polls and clear held keys on window refocus. |
| `MACBOX_PROMPTS` | `auto`, `playstation`, `xbox`, `keys` | `auto` | Button pictures: `auto` shows PlayStation symbols when a DualSense is connected at start, otherwise the title's Xbox ones; `keys` shows the keyboard keys. Only for title builds the prompt hook knows; others keep Xbox. |

### Profiling & Debugging
| Variable | Values | Default | Description |
|---|---|---|---|
| `MACBOX_READ_WATCH` | `0`, `1` | `0` | CPU read-watch diagnostics for `texback`. |
| `MACBOX_REFUSED_DUMP` | Windows path | unset | Write the container of each shader that does not translate to `<dir>/<hash>.dxbc` (outside the repository), for `tools/macos/run.sh translate <dir>` offline. `MACBOX_REFUSED_DUMP_ALL=1` writes every shader. Game data: never commit or share. |
| `MTL_CAPTURE_ENABLED` | `0`, `1` | `0` | Enable Xcode Metal GPU Frame Capture attachment (`Debug -> Attach to Process`). |

## Presets by memory

`./macbox.sh` picks one of these by itself. To set one by hand:

```bash
# 16 GiB Apple Silicon Mac (lowest RAM footprint; run.sh also auto-applies these on <=16 GiB Macs)
MACBOX_GPU=metal MACBOX_METAL_RETINA=0 MACBOX_METAL_RT_COMPRESS=1 \
MACBOX_WINDOW_MAX=1280x720 MACBOX_METAL_MAX_TEX_DIM=128 MACBOX_METALFX_FG=0 \
  tools/macos/run.sh run --execute --console series-s /path/to/title.exe

# 24 GiB Apple Silicon Mac (best balance of stability, RAM, and FPS)
MACBOX_GPU=metal MACBOX_METAL_RETINA=0 MACBOX_METAL_RT_COMPRESS=1 \
MACBOX_WINDOW_MAX=1280x720 MACBOX_METAL_MAX_TEX_DIM=256 \
  tools/macos/run.sh run --execute /path/to/title.exe

# 32 GiB+ Apple Silicon Mac (higher visual fidelity)
MACBOX_GPU=metal MACBOX_METAL_RT_COMPRESS=1 \
MACBOX_WINDOW_MAX=1920x1080 MACBOX_METAL_MAX_TEX_DIM=1024 \
  tools/macos/run.sh run --execute /path/to/title.exe

# Profiling a slow scene (prints GPU pass timings + CPU/memory breakdown)
MACBOX_GPU=metal MACBOX_LOG=info MACBOX_METAL_STATS=2 \
MACBOX_METAL_RETINA=0 MACBOX_METAL_RT_COMPRESS=1 MACBOX_WINDOW_MAX=1280x720 \
  tools/macos/run.sh run --execute /path/to/title.exe
```

## Controllers & Keyboard/Mouse

Wine is built with SDL2 (`tools/macos/build-deps.sh`). Xbox controllers work out of the box via XInput, and PlayStation 5 DualSense / DualSense Edge controllers work out of the box over USB and Bluetooth via direct HID input (`Cross` = A, `Circle` = B, `Square` = X, `Triangle` = Y, `L1`/`R1` = LB/RB, `L2`/`R2` = LT/RT, `L3`/`R3` = LS/RS, `Options` = Menu, `Create` or Touchpad click = View). `tools/macos/run.sh` turns rumble off (`MACBOX_PAD_RUMBLE=0`); set `MACBOX_PAD_RUMBLE=1` to keep it. For DualShock 4 controllers, if HID input conflicts with SDL2, disable hidraw in the Wine prefix registry (`HKLM\System\CurrentControlSet\Services\WineBus` → `DisableHidraw = 1`).

A Wine built without SDL2 (on macOS, only the IOHID bus) lists a DualSense as a plain HID gamepad, and XInput then has no pad. MacBox reads DualSense and DualSense Edge pads through HID itself in that case: an XInput slot with no pad takes the next such pad (cross A, circle B, square X, triangle Y, options Menu, create and the touchpad View; no rumble). `MACBOX_HID_PADS=0` turns this off.

When no physical controller is connected, keyboard + mouse drive a virtual Xbox gamepad:
- **Left stick:** `W` / `A` / `S` / `D`
- **Right stick (camera/aim):** Click inside the game window to capture & hide the cursor for native relative mouse-look (`Esc`, `F8`, or losing focus releases), or `I` / `J` / `K` / `L`
- **Triggers:** `Right Click` / `Z` (LT), `Left Click` / `C` (RT)
- **Shoulders:** `Scroll Up` / `Q` (LB), `Scroll Down` / `E` (RB)
- **Buttons:** `Space` / `Enter` (A), `Esc` / `Backspace` (B), `X` (X), `Y` (Y), `F` / `H` (LS / RS), `Tab` (Menu), `V` (View), Arrow keys (D-pad)

## Game Test Suite

`cargo xtask suite ui` serves a local page that drives the running game to fixed spots and measures known rendering bugs there; see [suite.md](suite.md).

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
