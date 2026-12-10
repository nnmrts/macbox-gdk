# Source provenance

| Component | Source and notice |
|---|---|
| XMA decoder and tables | Adapted from FFmpeg's `libavcodec/wmaprodec.c` and `wmaprodata.h` under LGPL-2.1-or-later. The Rust files identify the upstream copyright holders and their GPL licensing choice. |
| Texture layout | AMD addrlib, distributed with Mesa. The MIT notice accompanies `crates/gdk-formats/src/texture.rs`. |
| GameInput controller labels | Rust ABI fields and label values follow Microsoft's public [GameInput v0 declarations](https://github.com/microsoftconnect/GameInput/blob/main/include/v0/GameInput.h). |
| Gamepad button prompts | `crates/gdk-hle/src/prompts.rs` and `crates/gdk-hle/src/prompts/` are ported from [larp](https://github.com/larpcity/larp) under GPL-3.0-or-later; `prompts/font.rs` follows larp's port of Darner (`tyr0nsur/Darner`, GPL-3.0-or-later). Each file names its source in its first line. |
| Shader replacement hook and shaders | `crates/gdk-gpu/src/shader_replace.rs` follows the design and file naming of larp's `crates/larp-gpu/src/shader_replace.rs` (CNF's larp fork, GPL-3.0-or-later): replace a program's code by hash, keep the translation's interface. `crates/gdk-gpu/shaders/replace/*.hlsl` are larp's `shaders/replace/*.hlsl` (GPL-3.0-or-later) with their bindings rewritten to this translator's interface; a few were written from our own translation instead. Each file's header says which, and `shaders/replace/README.md` how they were ported. |
| Shadow typed-view refresh | `crates/gdk-gpu/src/descriptor/shadow_refresh.rs` and `refresh_shadow_typed` in `crates/gdk-gpu/src/descriptor/metal.rs` are ported from [WinMac](https://github.com/sahib453/WinMac) (`crates/winmac-gpu/src/descriptor/metal.rs` at commit 3dda229, GPL-3.0-or-later, Copyright (C) 2026 WinMac contributors). Both name their source where the code starts. The wine-preloader signing in `setup.sh` follows `tools/macos/winmac.sh` from the same commit, credited in its comment. |
| GFX10 opcode names | Generated from Mesa's `aco_opcodes.py` at tag `mesa-22.3.0`. The Valve copyright and permission notice accompany `crates/gdk-shader/src/gfx10/opcodes.rs`. |
| Wine patches | The patches in `tools/macos/patches` declare [LGPL-2.1](licenses/LGPL-2.1.txt)-or-later. The view-tree patch identifies related upstream work. Its exact backport history and the original author of the host-mapping patch still need confirmation. The directory restart, CoreAudio timer, and `dbghelp` DWARF bounds-check patches target the public CrossOver 26.3.0 Wine source and are verified with authored x86-64 Windows probes. |
| Inherited loader, runtime and shader code | Source comments preserve known contributor credits and upstream revisions. The initial import does not identify an authoritative source and license grant for every file. |
| Wave synchronization and shader regressions | Inherited implementation notes attribute some workloads to observations of title shaders. The tests construct instructions and use a CPU model. Independent source authorization remains undocumented for these observations. |
| Console shader-container layouts | `crates/gdk-shader/src/native.rs` records layouts observed in shipped titles. The repository does not document authorization for the original samples or an independent derivation. |
| Trainer | `crates/gdk-gpu/src/natives.rs` follows the design that [ViceHook](https://github.com/0x000NULL/vicehook) (MIT) documents: bind native handlers by the id each one carries, and run queued calls from a detour on a handler that game scripts call every frame. No ViceHook code is used. |
| Native ids | The native ids and parameter types in `crates/gdk-gpu/src/natives.rs`, `xtask/src/suite/game.rs` and the scripts in `tools/macos/game/` come from the title's native database by the [ScriptHook VI](https://github.com/modpapi/scripthook-vi) contributors (`nativedb/db/1794606036`, commit `505c54a`), licensed [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). We read them from ViceHook's unchanged copy, `data/natives-1794606036.json`. Only ids and types are used. |
| BCPack constant tables | `crates/gdk-formats/src/bcpack-tables.bin` (77,982 bytes) holds the static rANS probability models, rank tables, BC7 control codes, and dictionaries required to decode console BCPack DirectStorage streams (explicitly exempted in `xtask/src/policy.rs`). |

Changes to the imported source on December 1, 2026 include store entitlement handling, diagnostic output checks, replacement loader test inputs and removal of a benchmark attributed to title shader disassembly. Keep upstream notices with redistributed files. The source and license questions noted in the table above are still open.

FFmpeg references: [decoder](https://github.com/FFmpeg/FFmpeg/blob/n7.1/libavcodec/wmaprodec.c) and [tables](https://github.com/FFmpeg/FFmpeg/blob/n7.1/libavcodec/wmaprodata.h). These references identify the notices. The exact FFmpeg import revision is unrecorded.

## Credits

This fork builds on [0xjohnnydev/macbox-gdk](https://github.com/0xjohnnydev/macbox-gdk) and [srt54558/macbox-gdk](https://github.com/srt54558/macbox-gdk) and their contributors. Their merged commits keep their authors.

These open upstream pull requests were ported by hand, so their commits here carry the porter's name and only the PR number:

| Commit | Taken from |
|---|---|
| `4197240` Masked stores: patch only real instruction starts | [#77](https://github.com/0xjohnnydev/macbox-gdk/pull/77) by [yspreen](https://github.com/yspreen) |
| `98b8f4c` XUser: every input device belongs to the user | [#76](https://github.com/0xjohnnydev/macbox-gdk/pull/76) by [yspreen](https://github.com/yspreen) |
| `81ac31c` Logging: write stderr directly | [#60](https://github.com/0xjohnnydev/macbox-gdk/pull/60) by [Ahmet-Dedeler](https://github.com/Ahmet-Dedeler) |
| `0177ba7` Descriptors: re-mirror slots whose view was cut short | [#71](https://github.com/0xjohnnydev/macbox-gdk/pull/71) by [Alexander-Gerontas](https://github.com/Alexander-Gerontas) |
