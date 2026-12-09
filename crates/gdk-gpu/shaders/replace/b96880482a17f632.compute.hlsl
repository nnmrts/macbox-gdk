// b96880482a17f632, compute: CS_ProjDecalReduceClassification_Vectorized (one group per 8 x 8 tile left in
// the classification's list: rebuilds each pixel's triangle from the visibility texture, interpolates
// position and normal, tests the pixel's projected decals; a tile with no hit leaves the list).
//
// Ported from larp (CNF's fork, GPL-3.0-or-later): shaders/replace/b96880482a17f632.compute.hlsl in
// src(3).zip. The algorithm and the console-side reasoning are larp's (its header; offsets below are the
// console program's). Only the bindings are rewritten, to macbox-gdk's interface for this program.
//
// Our interface (larp-shaders/work/b96880482a17f632/: interface.txt from tools/xlate, ours.ll from dxc -dumpbin
// of our translation):
//   b0 space0, 8 dwords: dword 4 = table 0 (root parameter 0), dword 5 = table 1 (root parameter 1). No
//     first-group dword (larp's Other(260) at dword 7).
//   t255 space1: view strides (bit 31: a typed view of an integer format; 0: no buffer view in the slot).
//   table slots: min((ud + b) >> 5, 2097151). Views as our translation types them (ours.ll):
//     table 0 +0x560 StructuredBuffer stride 48, +0xd80 RWStructuredBuffer stride 12, +0x3c0 StructuredBuffer
//     stride 8, +0x500 StructuredBuffer stride 1472, +0x220 StructuredBuffer stride 420, +0x760 Texture2D<uint4>;
//     table 1 +0x20 Texture2D<float4>, +0x40 RWStructuredBuffer stride 16, +0x60 RWStructuredBuffer stride 4,
//     +0x80 constants as a raw SRV (row r at byte 16 r).
//   Heap descriptors the program computes (the object's index and vertex buffers): s = min(b >> 5, 2097151),
//     and where t255[s] is 0, slot 2097150 (gdk_shader NULL_BUFFER_VIEW); read non-uniformly, raw, or as a
//     typed buffer (int4 where t255 marks it integer), as our translation does.
// numthreads (8, 8, 1) and WaveSize 32 as ours.ll (larp used 64 x 1 x 1; the thread index is SV_GroupIndex).
//
// Build: tools/check.sh b96880482a17f632 compute

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

ByteAddressBuffer view_strides : register(t255, space1);

static const uint HEAP_LAST = 2097151u;
static const uint NULL_BUFFER_VIEW = 2097150u;
static const uint VIEW_INTEGER = 0x80000000u;
static const uint MAX_ELEMENT = 134217727u;

struct S4 { uint d; };
struct S8 { uint d[2]; };
struct S12 { uint d[3]; };
struct S16 { uint d[4]; };
struct S48 { uint d[12]; };
struct S420 { uint d[105]; };
struct S1472 { uint d[368]; };

uint table_slot(uint table, uint b) { return min((table + b) >> 5u, HEAP_LAST); }
// A descriptor the console loads from the resource heap at byte b.
uint heap_slot(uint b)
{
    uint s = min(b >> 5u, HEAP_LAST);
    return view_strides.Load(s << 2u) == 0u ? NULL_BUFFER_VIEW : s;
}

ByteAddressBuffer srv_nu(uint i) { ByteAddressBuffer r = ResourceDescriptorHeap[NonUniformResourceIndex(i)]; return r; }

// Table 1 +0x80, row `row` of its constants.
uint4 table_cbv(uint slot, uint row) { ByteAddressBuffer b = ResourceDescriptorHeap[slot]; return b.Load4(row << 4u); }

float mul_legacy(float a, float b) { precise float p = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : p; }

struct Bindings
{
    uint objects;      // table 0 +0xd80: 12 bytes an object
    uint instances;    // table 0 +0x560: 48 bytes an instance; the dword at 32 holds the key
    uint key_views;    // table 0 +0x3c0: 8 bytes a key; the dword at 0 is a view, -1 none
    uint views;        // table 0 +0x500: 1472 bytes a view
    uint decals;       // table 0 +0x220: 420 bytes a decal
    uint decal_boxes;  // table 0 +0x760: texture, texel (decal, view) the decal's packed position
    uint4 c1;          // the constants' row 1
};

uint typed_index(uint s, uint i)
{
    if ((view_strides.Load(s << 2u) & VIEW_INTEGER) != 0u)
    {
        Buffer<int4> ib = ResourceDescriptorHeap[NonUniformResourceIndex(s)];
        return asuint(ib.Load(min(i, MAX_ELEMENT)).x);
    }
    Buffer<float4> fb = ResourceDescriptorHeap[NonUniformResourceIndex(s)];
    return asuint(fb.Load(min(i, MAX_ELEMENT)).x);
}

uint3 triangle_indices(uint w0, uint tri)
{
    uint s = heap_slot(w0 << 5u);
    if (int(w0) >= 0) {
        // 0x250-0x320: a typed index buffer, three entries a triangle.
        uint i = 3u * tri;
        return uint3(typed_index(s, i), typed_index(s, i + 1u), typed_index(s, i + 2u));
    }
    // 0x328-0x600: a packed buffer.
    ByteAddressBuffer b = srv_nu(s);
    uint e = b.Load((((b.Load(0u) << 4u) & 0x1ffff0u) | 12u) + (tri << 2u));
    uint2 h0 = b.Load2(0u);
    uint2 h1 = b.Load2(((e >> 17u) & 0x7ff0u) + 12u);
    uint base = (((h0.x << 4u) & 0x1ffff0u) | 12u) + (h0.y << 2u) + ((((h1.x << 2u) & 0x10000u) | (h1.y & 0xffffu)) << 1u);
    uint3 off = base + uint3((e << 1u) & 0xfeu, (e >> 6u) & 0xfeu, (e >> 13u) & 0xfeu);
    uint3 idx;
    [unroll] for (uint k = 0u; k < 3u; k++) {
        uint w = b.Load(off[k] & 0x7ffffffcu);
        idx[k] = ((off[k] >> 1u) & 1u) == 1u ? (w >> 16u) : (w & 0xffffu);
    }
    return idx;
}

struct Vertices
{
    uint slot;
    uint pos_word, nrm_word;
    float3 qbase; uint qorder; float3 qscale;
};

float3 vertex_position(Vertices v, uint i)
{
    uint fmt = v.pos_word & 31u;
    uint off = ((v.pos_word >> 3u) & 60u) * i + ((v.pos_word >> 7u) & 0x1fffffcu);
    ByteAddressBuffer b = srv_nu(v.slot);
    if (fmt == 3u) return asfloat(b.Load3(off));
    if (fmt != 2u) return float3(0.0f, 0.0f, 0.0f);
    uint2 r = b.Load2(off);
    precise float x = mad(float(r.x >> 8u), v.qscale.x, v.qbase.x);
    precise float y = mad(float((r.x & 0xffu) | ((r.y & 0xffffu) << 8u)), v.qscale.y, v.qbase.y);
    precise float z = mad(float(r.y >> 16u), v.qscale.z, v.qbase.z);
    precise float3 p = float3(x, y, z);
    if (v.qorder == 1u) p = float3(x, z, y);
    else if (v.qorder != 0u) p = float3(z, y, x);
    return p.zyx;
}

float3 octahedral(precise float x, precise float y)
{
    precise float z = (1.0f - abs(x)) - abs(y);
    precise float t = saturate(-z);
    precise float y2 = ((0.0f <= y) ? -t : t) + y;
    precise float x2 = ((0.0f <= x) ? -t : t) + x;
    precise float l = mad(z, z, mad(x2, x2, mul_legacy(y2, y2)));
    precise float r = rsqrt(l);
    return float3(mul_legacy(x2, r), mul_legacy(y2, r), mul_legacy(r, z));
}

float3 vertex_normal(Vertices v, uint i)
{
    uint fmt = v.nrm_word & 31u;
    if (fmt != 1u && fmt != 7u) return float3(0.0f, 0.0f, 0.0f);
    uint off = ((v.nrm_word >> 3u) & 60u) * i + ((v.nrm_word >> 7u) & 0x1fffffcu);
    uint n = srv_nu(v.slot).Load(off);
    const float k10 = asfloat(0x3b002008u);
    const float k8 = asfloat(0x3c008081u);
    if (fmt == 7u)
        return float3(mad(k10, float(n & 0x3ffu), -1.0f), mad(k10, float((n >> 10u) & 0x3ffu), -1.0f),
                      mad(k10, float((n >> 20u) & 0x3ffu), -1.0f));
    if (int(n) < 0)
        return octahedral(mad(k10, float(n & 0x3ffu), -1.0f), mad(k10, float((n >> 10u) & 0x3ffu), -1.0f));
    return octahedral(mad(k8, float(n & 0xffu), -1.0f), mad(k8, float((n >> 8u) & 0xffu), -1.0f));
}

bool pixel_hit(Bindings g, uint px, uint py, uint tile_texture)
{
    Texture2D<float4> vis_tex = ResourceDescriptorHeap[tile_texture];
    uint4 vis = asuint(vis_tex.Load(int3(px, py, 0)));
    if (vis.y == 0u) return false;

    StructuredBuffer<S48> instances = ResourceDescriptorHeap[g.instances];
    RWStructuredBuffer<S12> objects = ResourceDescriptorHeap[g.objects];
    StructuredBuffer<S8> key_views = ResourceDescriptorHeap[g.key_views];
    uint obj = (vis.y & 0xffffu) - 1u;
    uint key = instances[vis.y >> 16u].d[8] & 0xffffu;   // byte 32
    uint fields = objects[obj].d[2];                     // byte 8
    uint view = key_views[key].d[0];
    uint mask_set = (fields & g.c1.x) >> (firstbitlow(g.c1.x) & 31u);
    if (!(key != 0u && view != 0xffffffffu && mask_set < 64u)) return false;

    uint w0 = objects[obj].d[0];
    uint w1 = objects[obj].d[1];
    const float k24 = asfloat(0x33800001u);
    precise float bz = float(vis.z & 0xffffffu);
    precise float bw = float(vis.w & 0xffffffu);
    precise float b1 = saturate(mul_legacy(k24, bw));
    precise float b0 = saturate(mul_legacy(k24, bz));
    precise float b2 = saturate(mul_legacy(-bz, k24) + 1.0f) - b1;
    uint decal_part = (fields & g.c1.y) >> (firstbitlow(g.c1.y) & 31u);

    uint3 idx = triangle_indices(w0, vis.x & 0x7ffffu);

    Vertices v;
    v.slot = heap_slot(w1 << 5u);
    ByteAddressBuffer vb = srv_nu(v.slot);
    v.pos_word = vb.Load(0u);
    v.nrm_word = vb.Load(8u);
    v.qbase = 0.0f; v.qorder = 0u; v.qscale = 0.0f;
    if ((v.pos_word & 31u) == 2u) {
        uint4 q = vb.Load4(96u);
        v.qbase = asfloat(q.xyz); v.qorder = q.w;
        v.qscale = asfloat(vb.Load3(112u));
    }

    float3 p0 = vertex_position(v, idx.x), p1 = vertex_position(v, idx.y), p2 = vertex_position(v, idx.z);
    float3 n0 = vertex_normal(v, idx.x), n1 = vertex_normal(v, idx.y), n2 = vertex_normal(v, idx.z);
    precise float3 pos, nrm;
    [unroll] for (uint c = 0u; c < 3u; c++) {
        pos[c] = mad(p2[c], b2, mad(p1[c], b1, mul_legacy(p0[c], b0)));
        nrm[c] = mad(n2[c], b2, mad(n1[c], b1, mul_legacy(n0[c], b0)));
    }

    // The view's record (stride 1472): the decal mask chosen by mask_set (byte 448), the boxes' origin (128)
    // and extent (144), the first decal of the mask (160).
    StructuredBuffer<S1472> views = ResourceDescriptorHeap[g.views];
    uint mb = 112u + (mask_set << 2u);
    uint4 mask = uint4(views[view].d[mb], views[view].d[mb + 1u], views[view].d[mb + 2u], views[view].d[mb + 3u]);
    float3 origin = asfloat(uint3(views[view].d[32], views[view].d[33], views[view].d[34]));
    float3 extent = asfloat(uint3(views[view].d[36], views[view].d[37], views[view].d[38]));
    uint first_decal = views[view].d[40];
    precise float3 rel = pos - origin;
    precise float3 cell = float3(mul_legacy(extent.x, asfloat(0x3a001002u)),
                                 mul_legacy(extent.y, asfloat(0x3a802008u)),
                                 mul_legacy(extent.z, asfloat(0x3a001002u)));
    uint part = (0xc0u + 0x5cu * decal_part) >> 2u;

    StructuredBuffer<S420> decals = ResourceDescriptorHeap[g.decals];
    Texture2D<uint4> boxes = ResourceDescriptorHeap[g.decal_boxes];
    [loop] for (uint word = 0u; word < 4u; word++) {
        uint bits = word == 3u ? mask.w : word == 2u ? mask.z : word == 1u ? mask.y : mask.x;
        [loop] while (bits != 0u) {
            uint bit = firstbitlow(bits);
            bits ^= 1u << bit;
            uint r = bit + first_decal + (word << 5u);
            int bx = int(asfloat(decals[r].d[0]));
            uint half_word = decals[r].d[part];
            precise float scale = asfloat(decals[r].d[3]);
            precise float inv = 1.0f / mad(f16tof32(half_word), scale, 0.0f);
            uint box = boxes.Load(int3(bx, view, 0)).x;
            precise float dy = mul_legacy(mad(float((box >> 11u) & 0x3ffu) + 0.5f, -cell.y, rel.y), inv);
            precise float dx = mul_legacy(mad(float(box >> 21u) + 0.5f, -cell.x, rel.x), inv);
            precise float dz = mul_legacy(mad(float(box & 0x7ffu) + 0.5f, -cell.z, rel.z), inv);
            precise float d2 = mad(dz, dz, mad(dx, dx, mul_legacy(dy, dy)));
            if (1.0f > d2) {
                float3 dir = asfloat(uint3(decals[r].d[4], decals[r].d[5], decals[r].d[6]));
                precise float facing = mad(dir.z, nrm.z, mad(dir.x, nrm.x, mul_legacy(dir.y, nrm.y)));
                precise bool faces = !(0.0f >= facing);
                if (faces) return true;
            }
        }
    }
    return false;
}

groupshared uint pixel_hit_of[64];

[numthreads(8, 8, 1)]
[WaveSize(32)]
void main(uint3 group_id : SV_GroupID, uint t : SV_GroupIndex)
{
    uint table0 = ud[1].x, table1 = ud[1].y;

    // 0x1c-0x68: the tile's word, at the constants' z * w - 1 - group in the list (stride 4).
    uint4 c0 = table_cbv(table_slot(table1, 128u), 0u);
    RWStructuredBuffer<S4> tiles = ResourceDescriptorHeap[table_slot(table1, 96u)];
    uint tile = c0.w * c0.z + ~group_id.x;
    uint word = tiles[tile].d;
    if (word == 0xffffffffu) return;

    uint x0 = (word << 3u) & 0x7fff8u, y0 = ((word >> 16u) & 0xffffu) << 3u;
    if (c0.y <= y0 || c0.x <= x0) return;
    uint px = (t & 7u) | x0, py = y0 + (t >> 3u);
    bool inside = !(c0.y <= py || c0.x <= px);

    bool hit = false;
    if (inside) {
        Bindings g;
        g.objects = table_slot(table0, 3456u);
        g.instances = table_slot(table0, 1376u);
        g.key_views = table_slot(table0, 960u);
        g.views = table_slot(table0, 1280u);
        g.decals = table_slot(table0, 544u);
        g.decal_boxes = table_slot(table0, 1888u);
        g.c1 = table_cbv(table_slot(table1, 128u), 1u);
        hit = pixel_hit(g, px, py, table_slot(table1, 32u));

        // 0x16c0-0x16e8: the tile's mask (stride 16), all ones.
        if (t < 4u) {
            RWStructuredBuffer<S16> masks = ResourceDescriptorHeap[table_slot(table1, 64u)];
            masks[tile].d[t] = 0xffffffffu;
        }
    }

    pixel_hit_of[t] = hit ? 1u : 0u;
    GroupMemoryBarrierWithGroupSync();
    if (t == 0u) {
        uint any_hit = 0u;
        [unroll] for (uint i = 0u; i < 64u; i++) any_hit |= pixel_hit_of[i];
        if (any_hit == 0u) tiles[tile].d = 0xffffffffu;
    }
}
