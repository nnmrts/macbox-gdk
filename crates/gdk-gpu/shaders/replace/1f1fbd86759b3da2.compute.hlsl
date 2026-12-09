// 1f1fbd86759b3da2, compute: the per-tile projected-decal reduction (one group per 8 x 8 tile of the list:
// the pixels' positions are rebuilt from the visibility texture, their mean and radius taken, and each decal of
// the first valid pixel's mask whose sphere reaches the tile sets its bit in the tile's mask; a tile with no
// bit leaves the list).
//
// Ported from larp (CNF's fork, GPL-3.0-or-later): shaders/replace/1f1fbd86759b3da2.compute.hlsl in
// src(3).zip. The algorithm, the lane exchange through group memory and the console-side comments are larp's
// (its header; offsets below are the console program's). Only the bindings are rewritten, to macbox-gdk's
// interface for this program.
//
// Our interface (larp-shaders/work/1f1fbd86759b3da2/: interface.txt from tools/xlate, ours.ll from dxc -dumpbin
// of our translation):
//   b0 space0, 8 dwords: dword 4 = table 0, dword 5 = table 1. No first-group dword (larp's Other(260) at
//     dword 7): the tile is SV_GroupID.x, as ours.ll.
//   t255 space1: view strides (bit 31: integer typed view; 0: no buffer view in the slot).
//   table slots: min((ud + b) >> 5, 2097151). Views as our translation types them (ours.ll):
//     table 0 +0x560 StructuredBuffer stride 48, +0xd80 RWStructuredBuffer stride 12, +0x3c0 StructuredBuffer
//     stride 8, +0x500 raw SRV, +0x220 StructuredBuffer stride 420, +0x760 Texture2D<uint4>;
//     table 1 +0x20 Texture2D<float4>, +0x40 RWStructuredBuffer stride 16, +0x60 RWStructuredBuffer stride 4,
//     +0x80 constants as a raw SRV (row r at byte 16 r).
//   Heap descriptors the program computes: s = min(b >> 5, 2097151), slot 2097150 where t255[s] is 0; read
//     non-uniformly, raw, or as a typed buffer (int4 where t255 marks it integer).
// numthreads (64, 1, 1) as larp (ours.ll runs the console wave of 64 as 32 paired threads; the group size of
// the replacement is its own, taken from the converter's reflection by the bridge).
//
// Build: tools/check.sh 1f1fbd86759b3da2 compute

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

ByteAddressBuffer view_strides : register(t255, space1);

static const uint HEAP_LAST = 2097151u;
static const uint NULL_BUFFER_VIEW = 2097150u;
static const uint VIEW_INTEGER = 0x80000000u;
static const uint MAX_BYTE = 2147483584u;
static const uint MAX_ELEMENT = 134217727u;

struct S4 { uint d; };
struct S8 { uint d[2]; };
struct S12 { uint d[3]; };
struct S16 { uint d[4]; };
struct S48 { uint d[12]; };
struct S420 { uint d[105]; };

uint table_slot(uint table, uint b) { return min((table + b) >> 5u, HEAP_LAST); }
uint heap_slot(uint b)
{
    uint s = min(b >> 5u, HEAP_LAST);
    return view_strides.Load(s << 2u) == 0u ? NULL_BUFFER_VIEW : s;
}

ByteAddressBuffer srv_nu(uint i) { ByteAddressBuffer r = ResourceDescriptorHeap[NonUniformResourceIndex(i)]; return r; }

uint4 table_cbv(uint slot, uint row) { ByteAddressBuffer b = ResourceDescriptorHeap[slot]; return b.Load4(row << 4u); }

float mul_legacy(float a, float b) { precise float p = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : p; }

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
        // 0x268-0x338: a typed index buffer, three entries a triangle.
        uint i = 3u * tri;
        return uint3(typed_index(s, i), typed_index(s, i + 1u), typed_index(s, i + 2u));
    }
    // 0x340-0x614: a packed buffer.
    ByteAddressBuffer b = srv_nu(s);
    uint e = b.Load((((b.Load(0u) << 4u) & 0x1ffff0u) | 12u) + (tri << 2u));
    uint2 h0 = b.Load2(0u);
    uint2 h1 = b.Load2(((e >> 17u) & 0x7ff0u) + 12u);
    uint base = (((h0.x << 4u) & 0x1ffff0u) | 12u) + (h0.y << 2u) + ((((h1.x << 2u) & 0x10000u) | (h1.y & 0xffffu)) << 1u);
    uint3 off = base + uint3((e << 1u) & 0xfeu, (e >> 6u) & 0xfeu, (e >> 13u) & 0xfeu);
    uint3 idx;
    [unroll] for (uint k = 0u; k < 3u; k++) {
        uint w = b.Load(min(off[k] & 0x7ffffffcu, MAX_BYTE));
        idx[k] = ((off[k] >> 1u) & 1u) == 1u ? (w >> 16u) : (w & 0xffffu);
    }
    return idx;
}

struct Vertices
{
    uint slot;
    uint pos_word;
    float3 qbase; uint qorder; float3 qscale;
};

float3 vertex_position(Vertices v, uint i)
{
    uint fmt = v.pos_word & 31u;
    uint off = ((v.pos_word >> 3u) & 60u) * i + ((v.pos_word >> 7u) & 0x1fffffcu);
    ByteAddressBuffer b = srv_nu(v.slot);
    if (fmt == 3u) return asfloat(b.Load3(min(off, MAX_BYTE)));
    if (fmt != 2u) return float3(0.0f, 0.0f, 0.0f);
    uint2 r = b.Load2(min(off, MAX_BYTE));
    precise float x = mad(float(r.x >> 8u), v.qscale.x, v.qbase.x);
    precise float y = mad(float((r.x & 0xffu) | ((r.y & 0xffffu) << 8u)), v.qscale.y, v.qbase.y);
    precise float z = mad(float(r.y >> 16u), v.qscale.z, v.qbase.z);
    precise float3 p = float3(x, y, z);
    if (v.qorder == 1u) p = float3(x, z, y);
    else if (v.qorder != 0u) p = float3(z, y, x);
    return p.zyx;
}

bool pixel_position(uint table0, uint table1, uint consts, uint px, uint py, out float3 pos, out uint4 part)
{
    pos = float3(0.0f, 0.0f, 0.0f);
    part = uint4(0u, 0u, 0u, 0u);

    Texture2D<float4> vis_tex = ResourceDescriptorHeap[table_slot(table1, 32u)];
    uint4 vis = asuint(vis_tex.Load(int3(px, py, 0)));
    if (vis.y == 0u) return false;

    uint2 c1 = table_cbv(consts, 1u).xy;   // 0x134
    uint obj = (vis.y & 0xffffu) - 1u;
    StructuredBuffer<S48> instances = ResourceDescriptorHeap[table_slot(table0, 1376u)];
    uint key = instances[vis.y >> 16u].d[8] & 0xffffu;   // byte 32
    RWStructuredBuffer<S12> objects = ResourceDescriptorHeap[table_slot(table0, 3456u)];
    // 0x160: obj is -1 for a low half of 0, and the console's read of element -1 gives 0.
    bool has_obj = (vis.y & 0xffffu) != 0u;
    uint fields = 0u;
    if (has_obj) fields = objects[obj].d[2];
    StructuredBuffer<S8> key_views = ResourceDescriptorHeap[table_slot(table0, 960u)];
    uint view = key_views[key].d[0];
    uint mask_set = (fields & c1.x) >> (firstbitlow(c1.x) & 31u);
    if (!(key != 0u && view != 0xffffffffu && mask_set < 64u)) return false;

    uint w0 = 0u, w1 = 0u;
    if (has_obj) {
        w0 = objects[obj].d[0];
        w1 = objects[obj].d[1];
    }
    const float k24 = asfloat(0x33800001u);
    precise float bz = float(vis.z & 0xffffffu);
    precise float bw = float(vis.w & 0xffffffu);
    precise float b1 = saturate(k24 * bw);
    precise float b0 = saturate(k24 * bz);
    precise float b2 = saturate(-bz * k24 + 1.0f) - b1;
    uint decal_part = (fields & c1.y) >> (firstbitlow(c1.y) & 31u);

    uint3 idx = triangle_indices(w0, vis.x & 0x7ffffu);

    Vertices v;
    v.slot = heap_slot(w1 << 5u);
    ByteAddressBuffer vb = srv_nu(v.slot);
    v.pos_word = vb.Load(0u);
    v.qbase = 0.0f; v.qorder = 0u; v.qscale = 0.0f;
    if ((v.pos_word & 31u) == 2u) {
        uint4 q = vb.Load4(96u);
        v.qbase = asfloat(q.xyz); v.qorder = q.w;
        v.qscale = asfloat(vb.Load3(112u));
    }

    float3 p0 = vertex_position(v, idx.x), p1 = vertex_position(v, idx.y), p2 = vertex_position(v, idx.z);
    precise float3 p;
    [unroll] for (uint c = 0u; c < 3u; c++) p[c] = mad(p2[c], b2, mad(p1[c], b1, mul_legacy(p0[c], b0)));
    pos = p;
    part = uint4(mask_set, view, decal_part, 0u);
    return true;
}

groupshared uint4 lane_pos[64];
groupshared uint4 lane_part[64];
groupshared uint mask_words[4];

float3 tree_sum()
{
    precise float3 s8[8];
    [unroll] for (uint g = 0u; g < 8u; g++) {
        precise float3 x[8];
        [unroll] for (uint k = 0u; k < 8u; k++) x[k] = asfloat(lane_pos[8u * g + k].xyz);
        s8[g] = ((x[0] + x[1]) + (x[2] + x[3])) + ((x[4] + x[5]) + (x[6] + x[7]));
    }
    precise float3 r = ((s8[0] + s8[1]) + (s8[2] + s8[3])) + ((s8[4] + s8[5]) + (s8[6] + s8[7]));
    return r;
}

float squared_distance(float3 p, float3 mean)
{
    precise float dy = p.y - mean.y;
    precise float dx = p.x - mean.x;
    precise float dz = p.z - mean.z;
    precise float d2 = mad(dz, dz, mad(dx, dx, dy * dy));
    return d2;
}

[numthreads(64, 1, 1)]
void main(uint3 group_id : SV_GroupID, uint t : SV_GroupIndex)
{
    uint table0 = ud[1].x, table1 = ud[1].y;

    // 0x1c-0x4c: the tile's word, the group's own in the list (stride 4).
    uint tile = group_id.x;
    RWStructuredBuffer<S4> tiles = ResourceDescriptorHeap[table_slot(table1, 96u)];
    uint word = tiles[tile].d;
    if (word == 0xffffffffu) return;

    if (t < 4u) mask_words[t] = 0u;

    uint consts = table_slot(table1, 128u);
    uint4 c0 = table_cbv(consts, 0u);
    uint x0 = (word << 3u) & 0x7fff8u, y0 = ((word >> 16u) & 0xffffu) << 3u;
    if (c0.y <= y0 || c0.x <= x0) return;
    uint px = (t & 7u) | x0, py = y0 + (t >> 3u);
    bool inside = !(c0.y <= py || c0.x <= px);

    float3 pos = float3(0.0f, 0.0f, 0.0f);
    uint4 part = uint4(0u, 0u, 0u, 0u);
    bool valid = false;
    if (inside) valid = pixel_position(table0, table1, consts, px, py, pos, part);

    lane_pos[t] = valid ? uint4(asuint(pos), 1u) : uint4(0u, 0u, 0u, 0u);
    lane_part[t] = part;
    GroupMemoryBarrierWithGroupSync();

    if (inside) {
        uint count = 0u, first = 64u;
        [loop] for (uint j = 0u; j < 64u; j++) {
            uint w = lane_pos[j].w;
            count += w;
            if (w != 0u && first == 64u) first = j;
        }
        if (count != 0u) {
            float3 sum = tree_sum();
            precise float rc = 1.0f / float(count & 0xffu);
            precise float3 mean = sum * rc;
            precise float far2 = asfloat(0xff800000u);
            [loop] for (uint k = 0u; k < 64u; k++) {
                uint4 r = lane_pos[k];
                if (r.w != 0u) far2 = max(far2, squared_distance(asfloat(r.xyz), mean));
            }
            precise float radius = sqrt(far2);
            uint4 fp = lane_part[first];
            uint mask_set = fp.x, view = fp.y, decal_part = fp.z;

            // The view's record (1472 bytes, table 0 +0x500 raw).
            uint vr = view * 1472u;
            ByteAddressBuffer vw = ResourceDescriptorHeap[table_slot(table0, 1280u)];
            uint4 mask = vw.Load4(min(vr + (mask_set << 4u) + 448u, MAX_BYTE));
            float3 origin = asfloat(vw.Load3(min(vr + 128u, MAX_BYTE)));
            float3 extent = asfloat(vw.Load3(min(vr + 144u, MAX_BYTE)));
            uint first_decal = vw.Load(min(vr + 160u, MAX_BYTE));
            StructuredBuffer<S420> dc = ResourceDescriptorHeap[table_slot(table0, 544u)];
            Texture2D<uint4> boxes = ResourceDescriptorHeap[table_slot(table0, 1888u)];
            precise float3 cell = float3(asfloat(0x3a001002u) * extent.x,
                                         asfloat(0x3a802008u) * extent.y,
                                         asfloat(0x3a001002u) * extent.z);
            precise float3 rel = mean - origin;
            uint half_at = (0xc0u + 0x5cu * decal_part) >> 2u;

            [loop] for (uint i = t;;) {
                uint m = (i >> 5u) == 3u ? mask.w : (i >> 5u) == 2u ? mask.z : (i >> 5u) == 1u ? mask.y : mask.x;
                uint bit = 1u << (i & 31u);
                if ((m & bit) != 0u) {
                    uint r = first_decal + i;
                    int bx = int(asfloat(dc[r].d[0]));
                    uint half_word = dc[r].d[half_at];
                    precise float scale = asfloat(dc[r].d[3]);
                    precise float reach = mad(f16tof32(half_word), scale, radius);
                    precise float reach2 = reach * reach;
                    uint box = boxes.Load(int3(bx, view, 0)).x;
                    precise float dy = mad(float((box >> 11u) & 0x3ffu) + 0.5f, -cell.y, rel.y);
                    precise float dx = mad(float(box >> 21u) + 0.5f, -cell.x, rel.x);
                    precise float dz = mad(float(box & 0x7ffu) + 0.5f, -cell.z, rel.z);
                    precise float d2 = mad(dz, dz, mad(dx, dx, dy * dy));
                    precise bool hit = d2 <= reach2;
                    if (hit) InterlockedOr(mask_words[i >> 5u], bit);
                }
                i += 64u;
                if (i > 127u) break;
            }
        }
    }

    GroupMemoryBarrierWithGroupSync();

    if (inside && t < 4u) {
        RWStructuredBuffer<S16> masks = ResourceDescriptorHeap[table_slot(table1, 64u)];
        masks[tile].d[t] = mask_words[t];
    }
    if (t == 0u && (mask_words[0] | mask_words[1] | mask_words[2] | mask_words[3]) == 0u) {
        tiles[tile].d = 0xffffffffu;
    }
}
