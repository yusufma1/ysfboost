// Contrast-adaptive sharpening (RCAS-style), clamped to the local min/max so it
// cannot clip or create halos.

Texture2DArray<float4> src : register(t0);
RWTexture2DArray<float4> dst : register(u0);

cbuffer UpscaleCB : register(b0)
{
    float2 src_size;
    float2 dst_size;
    float2 inv_scale;
    float sharpness; // 0..1
    uint slice;
};

float luma(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;

    int w = (int)src_size.x;
    int h = (int)src_size.y;
    int2 p = (int2)id.xy;
    int2 pmax = int2(w - 1, h - 1);

    float3 c = src.Load(int4(clamp(p, int2(0, 0), pmax), (int)slice, 0)).rgb;
    float3 n = src.Load(int4(clamp(p + int2(0, -1), int2(0, 0), pmax), (int)slice, 0)).rgb;
    float3 s = src.Load(int4(clamp(p + int2(0, 1), int2(0, 0), pmax), (int)slice, 0)).rgb;
    float3 e = src.Load(int4(clamp(p + int2(1, 0), int2(0, 0), pmax), (int)slice, 0)).rgb;
    float3 wv = src.Load(int4(clamp(p + int2(-1, 0), int2(0, 0), pmax), (int)slice, 0)).rgb;

    float lc = luma(c);
    float ln = luma(n);
    float ls = luma(s);
    float le = luma(e);
    float lw = luma(wv);

    // Normalised contrast-adaptive lobe.
    float mn = min(lc, min(min(ln, ls), min(le, lw)));
    float mx = max(lc, max(max(ln, ls), max(le, lw)));
    float range = mx - mn;
    float lobe = saturate(range * 4.0) * sharpness;

    // Local Laplacian contribution weighted by the neighbour luma differences.
    float3 lap = c * 4.0 - (n + s + e + wv);
    float3 sharp = c + lap * (0.25 * lobe);

    float3 lo = min(c, min(min(n, s), min(e, wv)));
    float3 hi = max(c, max(max(n, s), max(e, wv)));
    sharp = clamp(sharp, lo, hi);

    dst[int3((int2)id.xy, (int)slice)] = float4(saturate(sharp), 1.0);
}
