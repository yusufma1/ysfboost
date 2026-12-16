// Coarse-to-fine block matching on a luma pyramid level.
// Each thread group handles one output cell (8x8 source pixels at this level).
// 64 threads each evaluate one candidate offset in [-4, 3]^2 and a packed
// min-reduction picks the best SAD (plus a small smoothness penalty).

Texture2D<float> prevL : register(t0);
Texture2D<float> currL : register(t1);
Texture2D<int2> coarse : register(t2);
RWTexture2D<int2> outFlow : register(u0);
RWTexture2D<float> outSad : register(u1);

cbuffer FlowCB : register(b0)
{
    uint2 dim;        // luma level dimensions
    uint2 out_dim;    // flow grid dimensions (= ceil(dim / 8))
    uint2 coarse_dim; // flow grid dimensions of the coarser level
    uint has_coarse;  // 0 at the coarsest level
    float lambda;     // smoothness penalty weight
    uint pad0;
};

groupshared float gCur[64];
groupshared uint gBest[64];

[numthreads(8, 8, 1)]
void main(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID, uint gi : SV_GroupIndex)
{
    if (any(gid.xy >= out_dim)) return;

    int2 base = (int2)gid.xy * 8;
    int2 dmax = (int2)dim - 1;

    {
        int2 p = min(base + (int2)tid.xy, dmax);
        gCur[gi] = currL.Load(int3(p, 0));
    }
    GroupMemoryBarrierWithGroupSync();

    int2 pred = int2(0, 0);
    if (has_coarse != 0)
    {
        uint2 cidx = min(gid.xy / 2, coarse_dim - 1);
        int2 c = coarse.Load(int3((int2)cidx, 0));
        pred = c * 2;
    }

    int2 cand = (int2)tid.xy - int2(4, 4);
    float sad = 0.0;
    [unroll]
    for (uint k = 0; k < 64; k++)
    {
        int2 local = int2((int)(k & 7), (int)(k >> 3));
        int2 p = base + local + pred + cand;
        p = clamp(p, int2(0, 0), dmax);
        sad += abs(gCur[k] - prevL.Load(int3(p, 0)));
    }
    sad += lambda * length((float2)cand);

    uint quant = min((uint)(sad * 256.0), 0x7FFFFFu);
    gBest[gi] = (quant << 8) | gi;
    GroupMemoryBarrierWithGroupSync();

    [unroll]
    for (uint s = 32; s > 0; s >>= 1)
    {
        if (gi < s)
        {
            gBest[gi] = min(gBest[gi], gBest[gi + s]);
        }
        GroupMemoryBarrierWithGroupSync();
    }

    if (gi == 0)
    {
        uint packed = gBest[0];
        uint bestIndex = packed & 0xFFu;
        int2 bestCand = int2((int)(bestIndex & 7u), (int)(bestIndex >> 3)) - int2(4, 4);
        outFlow[gid.xy] = pred + bestCand;
        outSad[gid.xy] = (float)(packed >> 8) / 256.0 / 64.0;
    }
}
