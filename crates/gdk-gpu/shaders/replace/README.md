# Replacement shaders

Hand-written stand-ins for title programs, used instead of their translation (`src/shader_replace.rs`). The file name is the key: `<hash>.<stage>.hlsl`, where `<hash>` is the program's 16-digit hash as `shader translated` log lines print it, and `<stage>` is `compute` or `pixel`. `build.rs` compiles every file here with the helper DXC (profile `cs_6_6` or `ps_6_6`, entry `main`) and builds them into the runtime. `MACBOX_SHADER_REPLACE=0` turns them off (`docs/macos.md`).

## Where they come from

Most are larp's `shaders/replace/*.hlsl` (CNF's larp fork, GPL-3.0-or-later), with only their bindings rewritten to this translator's interface. A few were written from our own translation of the program instead. Each file's header says which.

How the bindings were rewritten, read off our translation's interface:
- The slot for byte `b` of a table is `min((ud + b) >> 5, 2097151)`. There is no t252 list and there are no t253 shifts. Constant views are raw SRVs read from byte 0.
- There is no first-group dword: `SV_GroupID` is used as it is.
- t255 space1 holds strides, with bit 31 marking a typed view of an integer format. Typed reads and writes take the int4 path there, as ours does. Heap buffer descriptors fall back to slot 2097150 where t255 is 0.
- Views our translation reads as `StructuredBuffer` (with its stride) are read that way here too. Elsewhere, larp's raw reads stay raw.

## What was checked

- Every file compiles.
- Our root signature was given to it and to our own translation, and both went through Apple's Metal shader converter with the bridge's settings. For compute, the Metal pipeline was built too.
- Its declared bindings and handle kinds were compared with the translation's.
- In game, all 20 load without a refusal (`shader replaced` lines).

That doesn't prove each one computes the same thing as the console program. Two keep larp's group size where our translation's differs; the bridge takes the group size from the code it is given.

## Adding one

A replacement may bind part of the translation's interface and nothing else. It must have no root signature of its own (`RTS0`), or it is refused. Shaders that need hardware ray tracing (`RayQuery` on the acceleration-structure slot) must not go here while that is off by default.
