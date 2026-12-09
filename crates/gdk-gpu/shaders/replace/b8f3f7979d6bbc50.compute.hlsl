// b8f3f7979d6bbc50, compute: CS_WriteRasterClassificationResults (sorts the screen's 16 x 16 tiles into the
// lists of their classes; one thread a tile, 1024 a group).
//
// Ported from larp (CNF's fork, GPL-3.0-or-later): shaders/replace/b8f3f7979d6bbc50.compute.hlsl in
// src(3).zip. The algorithm, the thread numbering, the host-wave exchange and the comments on the console code
// are larp's (its header has the console-side reasoning; offsets below are the console program's). Only the
// bindings are rewritten, to macbox-gdk's interface for this program.
//
// Our interface (larp-shaders/work/b8f3f7979d6bbc50/: interface.txt from tools/xlate, ours.ll from dxc -dumpbin
// of our translation):
//   b0 space0, 8 dwords: dword 4 = table at root parameter 0, dword 5 = table at root parameter 1 (descriptor
//     index x 32). No first-group dword (larp's Other(260) at dword 6).
//   t255 space1: view strides; bit 31 marks a typed view of an integer format.
//   heap index of byte b of a table: min((ud + b) >> 5, 2097151); raw views begin at the console view's base
//   (no shifts), constant views are raw SRVs read from byte 0.
//   table 0 +0x780: RWBuffer<float4>, or RWBuffer<int4> where t255 marks it integer (ours.ll: one handle of
//     each kind on the slot, chosen by the stride word);
//   table 1 +0x0: raw SRV (floats at bytes 68, 72); +0x20: RWStructuredBuffer stride 8, element c, byte 0;
//   +0x40: RWStructuredBuffer stride 100, element = the group, byte 4 c; +0x60: constant view, raw SRV, Load4 at 0.
// numthreads (1024, 1, 1) and WaveSize 32 as ours.ll.
//
// Build: tools/check.sh b8f3f7979d6bbc50 compute

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0 (dword 4), .y table 1 (dword 5)

ByteAddressBuffer view_strides : register(t255, space1);

static const uint HEAP_LAST = 2097151u;
static const uint VIEW_INTEGER = 0x80000000u;
static const uint MAX_ELEMENT = 134217727u;

struct Row8 { uint2 d; };
struct Row100 { uint d[25]; };

groupshared uint lds[929];
groupshared uint xch[32 * 26];

uint slot_at(uint table, uint b) { return min((table + b) >> 5u, HEAP_LAST); }

// Table 0 +0x780's typed view: element i as bits, read and written as our translation does.
uint4 words_load(uint slot, bool integer, uint i)
{
    if (integer) { RWBuffer<int4> v = ResourceDescriptorHeap[slot]; return asuint(v[i]); }
    RWBuffer<float4> f = ResourceDescriptorHeap[slot];
    return asuint(f[i]);
}
void words_store(uint slot, bool integer, uint i, uint4 x)
{
    if (integer) { RWBuffer<int4> v = ResourceDescriptorHeap[slot]; v[i] = asint(x); return; }
    RWBuffer<float4> f = ResourceDescriptorHeap[slot];
    f[i] = asfloat(x);
}

void divide(uint n, uint d, out uint q, out uint r)
{
    precise float rd = 1.0f / float(d);
    precise float rds = 4294966784.0f * rd;
    uint e = uint(rds);
    q = uint((uint64_t(n) * uint64_t(e + uint((uint64_t(e) * uint64_t((0u - d) * e)) >> 32ull))) >> 32ull);
    r = n - q * d;
    if (d <= r) { r -= d; q += 1u; }
    if (d <= r) { r -= d; q += 1u; }
}

[numthreads(1024, 1, 1)]
[WaveSize(32)]
void main(uint3 group_id : SV_GroupID)
{
    uint4 u = ud[1u];
    uint table0 = u.x;
    uint table1 = u.y;
    uint group = group_id.x;                    // s6

    lds[928u] = 0u;
    GroupMemoryBarrierWithGroupSync();
    uint first;
    InterlockedAdd(lds[928u], (WaveGetLaneIndex() == 0u) ? 32u : 0u, first);
    uint t = (WaveReadLaneFirst(first) + WaveGetLaneIndex()) % 1024u;   // v0
    uint lane = WaveGetLaneIndex();
    uint host_wave = t >> 5u;
    uint w = t >> 6u;
    bool upper = (host_wave & 1u) != 0u;

    uint gid = (group << 10u) + t;              // 0x24

    // 0x2c-0x44: table 1 +0x60, constants: s8 = .x, s9 = .y (the count), s10 = .z (tiles in a row).
    ByteAddressBuffer cv = ResourceDescriptorHeap[slot_at(table1, 96u)];
    uint4 k = cv.Load4(0u);
    uint count = k.y;
    uint width = k.z;
    // 0x38: table 0 +0x780, the typed buffer read at 0x124 and written at 0x10f4.
    uint words = slot_at(table0, 1920u);
    bool words_int = (view_strides.Load(words << 2u) & VIEW_INTEGER) != 0u;

    uint x, y;
    divide(gid, width, y, x);

    // 0x80, 0xa4, 0xdc-0xf8: table 1 +0x0, the floats at bytes 68 and 72.
    ByteAddressBuffer sv = ResourceDescriptorHeap[slot_at(table1, 0u)];
    float edge_x = asfloat(sv.Load(68u));
    float edge_y = asfloat(sv.Load(72u));
    bool in_x = edge_x > float(x << 4u);
    bool in_y = edge_y > float(y << 4u);

    bool live = false;
    uint word = 0u;
    if (in_x && in_y && gid < count)
    {
        word = words_load(words, words_int, min((count << 1u) + gid, MAX_ELEMENT)).x;
        live = true;
    }

    uint x0, y0;
    divide(group << 10u, width, y0, x0);
    bool live0 = edge_x > float(x0 << 4u) && edge_y > float(y0 << 4u) && (group << 10u) < count;

    uint mask = 0u;
    if (live && (word & 1u) != 0u)
    {
        bool b10 = ((word >> 10u) & 1u) != 0u;
        bool b11 = ((word >> 11u) & 1u) != 0u;
        bool b13 = ((word >> 13u) & 1u) != 0u;
        bool a = (word & 0x200u) == 0u && ((word & 16u) | ((k.x >> 8u) & 1u)) != 0u;
        uint c0;
        if ((word & 2u) == 0u)
        {
            if (b11) c0 = b10 ? 15u : (a ? 12u : 10u);
            else c0 = b10 ? 6u : (a ? 3u : 1u);
        }
        else
        {
            if (b11) c0 = a ? (b10 ? 14u : 11u) : (b10 ? 13u : 9u);
            else c0 = a ? (b10 ? 5u : 2u) : (b10 ? 4u : 0u);
        }
        mask = 1u << c0;
        if ((word & 0x2004u) != 0u)
        {
            uint c1 = (((word >> 6u) & 1u) | 18u) + (b13 ? 2u : 0u);
            mask |= 1u << c1;
        }
    }

    uint below[25];
    uint live_lanes = WaveActiveBallot(live).x;
    [unroll]
    for (uint c = 0u; c < 25u; c += 1u)
    {
        bool in_c = live && (mask & (1u << c)) != 0u;
        below[c] = WavePrefixCountBits(in_c);
        uint n = WaveActiveCountBits(in_c);
        if (lane == 0u)
            xch[host_wave * 26u + c] = n;
    }
    if (lane == 0u)
        xch[host_wave * 26u + 25u] = (live_lanes != 0u) ? 1u : 0u;

    if (live0 && t < 800u)
        lds[t] = 0u;
    GroupMemoryBarrierWithGroupSync();          // 0xf34

    uint lower_wave = (host_wave & ~1u) * 26u;
    uint upper_wave = lower_wave + 26u;
    bool writer = live && lane == firstbitlow(live_lanes) && (!upper || xch[lower_wave + 25u] == 0u);
    if (writer)
    {
        [unroll]
        for (uint c = 0u; c < 25u; c += 1u)
            lds[(w + (c << 5u))] = xch[lower_wave + c] + xch[upper_wave + c];
    }
    GroupMemoryBarrierWithGroupSync();          // 0xfbc

    // 0xfc0-0x1050: sums, and the group's first element: element s6, dword c of table 1 +0x40 (stride 100).
    if (live0 && t < 25u)
    {
        uint c = t;
        uint sum = 0u;
        [unroll]
        for (uint v = 0u; v < 16u; v += 1u)
        {
            uint at = v + (c << 5u);
            uint n = lds[at];
            lds[at] = sum;
            sum += n;
        }
        RWStructuredBuffer<Row100> bv = ResourceDescriptorHeap[slot_at(table1, 64u)];
        lds[800u + c] = bv[group].d[c];
    }
    GroupMemoryBarrierWithGroupSync();          // 0x105c

    // 0x1060-0x110c: per class, element c of table 1 +0x20 (stride 8), dword 0.
    if (live)
    {
        RWStructuredBuffer<Row8> fv = ResourceDescriptorHeap[slot_at(table1, 32u)];
        uint value = (y << 8u) | x | (word << 16u);
        [unroll]
        for (uint c = 0u; c < 25u; c += 1u)
        {
            if ((mask & (1u << c)) != 0u)
            {
                uint first_c = fv[c].d.x;
                uint in_wave = below[c] + (upper ? xch[lower_wave + c] : 0u);
                uint at = first_c + lds[800u + c] + lds[w + (c << 5u)] + in_wave;
                words_store(words, words_int, min(at, MAX_ELEMENT), uint4(value, value, value, value));
            }
        }
    }
}
