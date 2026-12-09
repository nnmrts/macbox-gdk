// a1bf269d5b19f025, compute: CS_SortRayTiles (the scattering chain's sort of the classified ray-tile lists).
//
// Ported from larp (CNF's fork, GPL-3.0-or-later): shaders/replace/a1bf269d5b19f025.compute.hlsl in
// src(3).zip. The algorithm, its comments on the console code and its LDS model are larp's; read that file's
// header for the console-side reasoning (offsets below are the console program's, as there). Only the
// bindings are rewritten, to macbox-gdk's interface for this program (our translation's, which the host keeps:
// crates/gdk-gpu/src/shader_replace.rs).
//
// Our interface, from our translation of the same container (gdk_shader::emit::translate_with with the run's
// logged options; its DXIL disassembled with dxc -dumpbin):
//   user data b0 space0, 8 dwords: dword 4 = table at root parameter 0, dword 5 = table at root parameter 1,
//     each the byte offset of the table's first descriptor in the view heap (descriptor index x 32); no
//     first-group dword (larp's Other(260) at dword 6): our host dispatches the console's groups as they are.
//   t255 space1: the view-stride table (gdk_shader VIEW_STRIDES): per heap index, the buffer view's stride, bit
//     31 (VIEW_INTEGER) set for a typed view of an integer format.
//   ResourceDescriptorHeap: the descriptor at byte b of a table is heap index min((ud + b) >> 5, 2097151)
//     (HEAP_VIEWS - 1). No t252 slot lists and no t253 shifts: our raw views begin at the console view's base.
//   table 1 +0x0: RWByteAddressBuffer (the counts); +0x20 (A) and +0x40 (B): typed buffers, read and written
//     as RWBuffer<float4>, or as RWBuffer<int4> where the stride table marks the view integer (as our
//     translation does); table 0 +0xca0: a constant view read as a raw SRV, constants at byte 0x970.
// Kept from our translation and not in larp's file: the guard of 16384 passes on each list loop (the program
// ends there, as our translation's does), and the integer/float choice per view.
// Left out from larp's file: its element clamp (min 134217727); our translation has none, and a typed read
// or write past the view gives 0 or is dropped on the host.
//
// Build (larp's flags, apps/larp/build.rs): from /Users/nnmrts/projects/macbox-gdk-work/larp-shaders,
//   /usr/local/bin/dxc-3.7 -nologo -T cs_6_6 -E main -HV 2021 -O3 -Qstrip_reflect \
//     -Fo replacements/a1bf269d5b19f025.compute.dxil src/a1bf269d5b19f025.compute.hlsl

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

ByteAddressBuffer view_strides : register(t255, space1);

static const uint HEAP_LAST = 2097151u;        // gdk_shader HEAP_VIEWS - 1
static const uint VIEW_INTEGER = 0x80000000u;  // gdk_shader VIEW_INTEGER
static const uint GUARD = 16384u;              // our translation's loop guard

uint slot_at(uint table, uint b) { return min((table + b) >> 5u, HEAP_LAST); }
bool integer_view(uint slot) { return (view_strides.Load(slot << 2u) & VIEW_INTEGER) != 0u; }

// Table 1 +0x20 (A) and +0x40 (B): element i of the typed view at a slot, as bits.
uint4 list_load(uint slot, bool integer, uint i)
{
    if (integer) { RWBuffer<int4> v = ResourceDescriptorHeap[slot]; return asuint(v[i]); }
    RWBuffer<float4> f = ResourceDescriptorHeap[slot];
    return asuint(f[i]);
}
void list_store(uint slot, bool integer, uint i, uint4 x)
{
    if (integer) { RWBuffer<int4> v = ResourceDescriptorHeap[slot]; v[i] = asint(x); return; }
    RWBuffer<float4> f = ResourceDescriptorHeap[slot];
    f[i] = asfloat(x);
}

// The console's LDS, 640 dwords, by byte address: past them a read gives 0 and a write or an add is dropped.
groupshared uint lds[640];
uint lds_ld(uint a) { uint i = a >> 2u; return i < 640u ? lds[i] : 0u; }
void lds_st(uint a, uint v) { uint i = a >> 2u; if (i < 640u) lds[i] = v; }

[numthreads(256, 1, 1)]
void main(uint3 group : SV_GroupID, uint index : SV_GroupIndex)
{
    uint g = group.x;                           // s6
    uint t = (g << 8u) + index;                 // v7, 0x24
    uint t4 = t << 2u;                          // v5, 0x40

    lds_st(t4, 0u);                             // 0x54

    // 0x60: the count, the dword at byte g * 32 of table 1 +0x0's buffer.
    RWByteAddressBuffer counts = ResourceDescriptorHeap[slot_at(ud[1].y, 0u)];
    uint n = counts.Load(g << 5u);
    uint list_a = slot_at(ud[1].y, 0x20u);      // 0x44
    uint list_b = slot_at(ud[1].y, 0x40u);      // 0x4c
    GroupMemoryBarrierWithGroupSync();          // 0x6c

    // 0x74-0x90: the list's first element, c0 * g * c1.
    ByteAddressBuffer consts = ResourceDescriptorHeap[slot_at(ud[1].x, 0xca0u)];
    uint2 c = consts.Load2(0x970u);
    uint base = c.x * g * c.y;                  // s20

    // 0x98-0xb4: the thread's words.
    uint chunk = (n + 255u) >> 8u;
    uint first = chunk * t;
    uint end = min(n, first + chunk);
    bool mine = first < end;                    // vcc

    // Pass 1, histogram of byte 2 of the inverted word of B (0xb8-0x11c).
    if (mine)
    {
        bool bi = integer_view(list_b);
        uint pass = 0u;
        for (uint i = first;;)
        {
            uint x = list_load(list_b, bi, base + i).x;                  // 0xf0
            InterlockedAdd(lds[(~(x >> 16u)) & 0xFFu], 1u);              // 0xfc-0x10c
            if (++i == end) break;                                        // 0x114
            if (++pass >= GUARD) return;
        }
    }
    GroupMemoryBarrierWithGroupSync();            // 0x128

    // The scan (0x12c-0x268).
    uint bin = lds_ld(t4);                      // 0x12c
    uint below = 0u;                            // 0x138-0x1a8
    for (uint j = t & ~63u; j != t; ++j) below += lds_ld(j << 2u);
    GroupMemoryBarrierWithGroupSync();
    if ((t & 63u) == 63u) lds_st(1028u + ((t >> 6u) << 2u), below + bin);   // 0x1c0-0x1d4
    GroupMemoryBarrierWithGroupSync();            // 0x1e4
    if (t == 0u)                                // 0x1e8-0x240
    {
        lds[256] = 0u;
        uint sum = 0u;
        for (uint k = 1u;;)
        {
            sum += lds[256u + k];
            lds[256u + k] = sum;
            if (++k > 3u) break;
        }
    }
    GroupMemoryBarrierWithGroupSync();            // 0x250
    lds_st(1280u + t4, lds_ld(1024u + ((t >> 6u) << 2u)) + below);       // 0x258-0x268
    GroupMemoryBarrierWithGroupSync();            // 0x274

    // Pass 1, scatter of B into A (0x27c-0x308).
    if (mine)
    {
        bool ai = integer_view(list_a), bi = integer_view(list_b);
        uint pass = 0u;
        for (uint i = first;;)
        {
            uint x = list_load(list_b, bi, base + i).x;                  // 0x2b0
            uint o;
            InterlockedAdd(lds[320u + ((~(x >> 16u)) & 0xFFu)], 1u, o);  // 0x2bc-0x2cc
            uint p = base + o;                                            // 0x2d8
            uint4 e = list_load(list_a, ai, p);                          // 0x2dc
            list_store(list_a, ai, p, uint4(x, e.y, e.z, e.w));          // 0x2f4
            if (++i == end) break;                                        // 0x2fc
            if (++pass >= GUARD) return;
        }
    }
    lds_st(t4, 0u);                             // 0x31c
    AllMemoryBarrierWithGroupSync();            // 0x328-0x32c

    // Pass 2, histogram of byte 3 of the inverted word of A (0x330-0x38c).
    if (mine)
    {
        bool ai = integer_view(list_a);
        uint pass = 0u;
        for (uint i = first;;)
        {
            uint x = list_load(list_a, ai, base + i).x;                  // 0x360
            InterlockedAdd(lds[((~(x >> 22u)) & 0x3FCu) >> 2u], 1u);     // 0x36c-0x37c
            if (++i == end) break;                                        // 0x384
            if (++pass >= GUARD) return;
        }
    }
    GroupMemoryBarrierWithGroupSync();            // 0x398

    // The scan again (0x39c-0x4a8).
    bin = lds_ld(t4);                           // 0x39c
    below = 0u;                                 // 0x3a4-0x414
    for (uint j2 = t & ~63u; j2 != t; ++j2) below += lds_ld(j2 << 2u);
    GroupMemoryBarrierWithGroupSync();
    if ((t & 63u) == 63u) lds_st(1028u + ((t >> 6u) << 2u), below + bin);   // 0x41c-0x424
    GroupMemoryBarrierWithGroupSync();            // 0x434
    if (t == 0u)                                // 0x438-0x48c
    {
        lds[256] = 0u;
        uint sum = 0u;
        for (uint k = 1u;;)
        {
            sum += lds[256u + k];
            lds[256u + k] = sum;
            if (++k > 3u) break;
        }
    }
    GroupMemoryBarrierWithGroupSync();            // 0x494
    lds_st(1280u + t4, lds_ld(1024u + ((t >> 6u) << 2u)) + below);       // 0x498-0x4a8
    GroupMemoryBarrierWithGroupSync();            // 0x4b4

    // Pass 2, scatter of A into B (0x4b8-0x534).
    if (mine)
    {
        bool ai = integer_view(list_a), bi = integer_view(list_b);
        uint pass = 0u;
        for (uint i = first;;)
        {
            uint x = list_load(list_a, ai, base + i).x;                  // 0x4e0
            uint o;
            InterlockedAdd(lds[320u + (((~(x >> 22u)) & 0x3FCu) >> 2u)], 1u, o);   // 0x4ec-0x4fc
            uint p = base + o;                                            // 0x508
            uint4 e = list_load(list_b, bi, p);                          // 0x50c
            list_store(list_b, bi, p, uint4(x, e.y, e.z, e.w));          // 0x524
            if (++i == end) break;                                        // 0x52c
            if (++pass >= GUARD) return;
        }
    }
}
