# Step 05: Optical flow (motion estimation)

## Goal
For frames A (previous) and B (current), produce a motion vector for every 8x8 block of the quarter-res image, plus a confidence value.
This is what makes frame generation and temporal stabilisation possible without engine motion vectors.

## Pipeline
1. **Luma + downscale**: convert B to luma (R8 or R16_FLOAT) at 1/2 res. Keep the previous frame's pyramid (swap, do not recompute).
2. **Pyramid**: 4 levels (L0 = 1/2 res, L1 = 1/4, L2 = 1/8, L3 = 1/16). Box filter 2x2.
3. **Coarse to fine block matching** (`flow_refine.hlsl`), from L3 down to L1:
   - Each thread group = one 8x8 pixel block at that level.
   - One thread per candidate offset (8x8 = 64 threads cover offsets -4..+3).
   - Start from the predicted vector (upsampled from the coarser level, x2). Zero at the top.
   - Compute SAD of the block against A shifted by `pred + candidate`. Add a small penalty `lambda * |candidate|` to prefer smooth motion.
   - Pick the minimum with a packed `(sad << 8 | index)` min-reduction in groupshared memory.
4. **Filter** (`flow_filter.hlsl`): 3x3 median on vectors to remove outliers.
5. **Confidence**: run the match backward as well (B to A at the same blocks). If `|F_ab + F_ba| > 1.5 px` then confidence is low. Also low if best SAD is high.
6. Output textures: `flow` = RG16_SINT (units: pixels at L1 res), `conf` = R8_UNORM.

## Block match sketch
```hlsl
Texture2D<float>  prevL : register(t0);
Texture2D<float>  currL : register(t1);
Texture2D<int2>   coarse: register(t2);
RWTexture2D<int2> outF  : register(u0);
cbuffer CB : register(b0) { uint2 dim; uint hasCoarse; float lambda; };

groupshared float gCur[64];
groupshared uint  gBest[64];

[numthreads(8,8,1)]
void main(uint3 gid:SV_GroupID, uint3 t:SV_GroupThreadID, uint gi:SV_GroupIndex)
{
    int2 base = int2(gid.xy) * 8;
    gCur[gi] = currL.Load(int3(base + int2(t.xy), 0));
    GroupMemoryBarrierWithGroupSync();

    int2 pred = hasCoarse ? coarse.Load(int3(gid.xy / 2, 0)) * 2 : int2(0,0);
    int2 cand = int2(t.xy) - 4;
    float sad = 0;
    for (uint k = 0; k < 64; k++) {
        int2 p = base + int2(k & 7, k >> 3) + pred + cand;
        p = clamp(p, int2(0,0), int2(dim) - 1);
        sad += abs(gCur[k] - prevL.Load(int3(p, 0)));
    }
    sad += lambda * length(float2(cand));
    gBest[gi] = (min((uint)(sad * 1024.0), 0x7FFFFF) << 8) | gi;
    GroupMemoryBarrierWithGroupSync();
    for (uint s = 32; s > 0; s >>= 1) {
        if (gi < s) gBest[gi] = min(gBest[gi], gBest[gi + s]);
        GroupMemoryBarrierWithGroupSync();
    }
    if (gi == 0) {
        uint w = gBest[0] & 0xFF;
        outF[gid.xy] = pred + int2(w & 7, w >> 3) - 4;
    }
}
```
Add a final sub-pixel refinement step at L1: fit a parabola to SAD at the best and its 4 neighbours (or just bilinear-sample for half-pixel candidates).

## Debug view (required)
Hotkey cycles: color / flow as HSV (hue = direction, value = magnitude) / confidence. This is how you verify correctness.

## Acceptance criteria
- A test clip with a panning camera shows a uniform flow color. A moving object shows its own color.
- Flow pass total (all levels + filter + confidence) under 1.5 ms at 1080p on GTX 1060.
- Static scene gives near-zero vectors with high confidence.
