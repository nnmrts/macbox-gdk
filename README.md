# MacBox GDK

Clean-room Xbox Series X|S (GDK) compatibility layer for Apple Silicon Macs and Windows. Combines a PE32+ loader, console runtime libraries (`xgameruntime`, `d3d12_xs`, `dstorage`, `GameInput`, `XMem`, `XAudio2`/`XMA`), an RDNA2-to-DXIL shader recompiler, and a native Apple Metal backend (`MACBOX_GPU=metal`).

User-supplied, unencrypted executables only. This repository contains no game files, keys, screenshots or DRM bypasses.

This is a fork of [srt54558/macbox-gdk](https://github.com/srt54558/macbox-gdk), which is a fork of [0xjohnnydev/macbox-gdk](https://github.com/0xjohnnydev/macbox-gdk). Report bugs in this fork at [nnmrts/macbox-gdk/issues](https://github.com/nnmrts/macbox-gdk/issues), not upstream. Credits for ported work are in [docs/provenance.md](docs/provenance.md#credits).

## Help test

- Run the game test suite on your Mac: [docs/suite.md](docs/suite.md).
- Watch results and progress on the community hub: https://5-222-53-218.sslip.io
- Ask questions in [the Fluxer channel](https://fluxer.com/channels/1574511353316511744/1574780172639412224).

## How changes are made

Much of the work here is done with AI coding agents. Changes land on `main` through an automated test gate that runs the game suite on the owner's Mac. Changes to scripts, build files and agent or CI configuration wait for the owner. All other code is checked by the tests only.

## Quick Start (macOS Apple Silicon)

### Prerequisites
- Apple Silicon Mac (M1/M2/M3/M4, 16 GiB+ RAM recommended; 24 GiB+ ideal for heavy titles) on **macOS 15+**
- **Rosetta 2**: `softwareupdate --install-rosetta --agree-to-license`
- **Xcode Command Line Tools**: `xcode-select --install`
- **Homebrew**: https://brew.sh
- **Apple Game Porting Toolkit (GPTK)** `.dmg` downloaded from [Apple Developer](https://developer.apple.com/download/all/?q=game%20porting%20toolkit) (provides `D3DMetal.framework` and `libmetalirconverter.dylib`)

### 1. Clone and build everything (one command)

```bash
git clone https://github.com/nnmrts/macbox-gdk.git
cd macbox-gdk
GPTK_DMG=/path/to/Game_Porting_Toolkit.dmg ./setup.sh
```

`./setup.sh` automatically installs Rust (`x86_64-pc-windows-gnullvm`), builds patched x86_64 CrossOver Wine, extracts `D3DMetal.framework` and `libmetalirconverter.dylib` (auto-detected from `~/Downloads` if `GPTK_DMG` is omitted), compiles the native Metal bridge (`target/metal`), and builds `gdk-run.exe`.

### 2. Run a title (one command — auto-tuned for your Mac)

`./macbox.sh` automatically detects your Mac's RAM and picks the best preset (`low-ram` for 16 GiB, `balanced` for 24 GiB, `quality` for 32+ GiB), enables native Apple Metal + PC keyboard/mouse controls, and keeps your shader cache cleanly pruned on your main SSD:

```bash
# Easiest: opens a macOS file picker (and remembers your last title next time!)
./macbox.sh

# Or pass the executable directly (auto-selects the best preset for your Mac)
./macbox.sh /path/to/your/title/executable.exe

# Optional: override preset or individual flags
./macbox.sh --preset low-ram /path/to/your/title/executable.exe
./macbox.sh --preset balanced --no-fg --data-dir /path/to/data /path/to/your/title/executable.exe

# Full flag reference
./macbox.sh --help
```

*(You can still invoke `tools/macos/run.sh` directly with `MACBOX_*` environment variables if you prefer.)*

> **Tip — Local SSD & pre-warming:** Keep title packages, caches, and save data outside this repository (the runtime rejects paths inside the source tree) and on a **local SSD** rather than a network share (streaming titles rely heavily on random DirectStorage IOPS). To avoid first-run shader compile stutters, you can pre-warm pipelines into your local cache beforehand:
> ```bash
> tools/macos/prewarm.sh /path/to/your/title/executable.exe
> ```
> (Add `MACBOX_KEYS='30:Enter:0.6'` if the title waits on a title screen.)
>
> **Tip — First launch / after updates:** On your first launch (or after a shader-compiler update), wait for shader translation and Metal binary-archive compilation to finish, then **restart the title once**. The restart loads all warm shaders and binary-archive shards up front for noticeably smoother frame pacing and fewer micro-stutters.

## Settings

`tools/macos/run.sh <subcommand> ...`:

| Argument | Meaning |
|---|---|
| `run --execute <exe>` | Load and run a title executable. |
| `--console series-s` | Report an Xbox Series S profile (20 CUs, ~7.6 GiB title RAM). The default. |
| `--console series-x` | Report an Xbox Series X profile (52 CUs, ~13.5 GiB title RAM). Heavier; for 24 GiB+ Macs. |
| `inspect <exe>` | Show PE headers, imports and metadata without running. |
| `config` | Print the resolved runtime configuration and paths. |

Environment variables, presets by memory and controls are in [docs/macos.md](docs/macos.md).

## Testing

```bash
cargo test --workspace        # host unit tests
cargo xtask policy            # clean-room asset and compliance checks
tools/macos/test-metal.sh     # synthetic Metal GPU tests under Wine
```

## Roadmap

- [ ] Cut remaining CPU time spent scanning and mirroring large shader-visible descriptor heaps during heavy multi-zone streaming.
- [ ] Cap long-session Metal texture/heap/staging allocations so extended runs stay flat on unified memory.
- [ ] Expand exact wave64-to-SIMD32 cross-half LDS/UAV ordering (`MACBOX_HALVES_ORDER`, `MACBOX_HALVES_LDS_ORDER`, `MACBOX_HALVES_ACROSS`) with minimal barrier cost.
- [ ] Reduce per-frame `gpu_ms` through tighter encoder batching, IR lowering cleanup, and redundant barrier elimination.
- [ ] Grow synthetic test coverage in `tests/fixtures/hle-probe` and `tools/macos/test-metal.sh`.

## Docs & Contributing

- [docs/macos.md](docs/macos.md): macOS Metal backend, environment variables, controls
- [docs/suite.md](docs/suite.md): the game test suite
- [docs/architecture.md](docs/architecture.md): crate layout and runtime data flow
- [docs/replay.md](docs/replay.md): single-frame GPU capture and offline replay
- [docs/asset-policy.md](docs/asset-policy.md): clean-room and static policy rules
- [CONTRIBUTING.md](CONTRIBUTING.md) / [DEVELOPING.md](DEVELOPING.md): workflow and PR guidelines

With a bug report, include your Mac model, the commit, the exact command, and `MACBOX_LOG=info` / `MACBOX_METAL_STATS=1` output. Keep it clean-room: no proprietary binaries, assets, screenshots or hashes.

## License

Declared GPL-3.0-or-later; see [LICENSE](LICENSE) and [docs/provenance.md](docs/provenance.md).
