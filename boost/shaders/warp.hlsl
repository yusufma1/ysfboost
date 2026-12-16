// Late-warp pass (Reflex 2 style): shift every output frame by the mouse motion
// that happened since the frame was captured. Runs as late as possible before
// present. HUD/static mask pixels stay unwarped.

Texture2DArray<float4> src : register(t0);
Texture2D<float> staticMask : register(t1);
SamplerState lin : register(s0);
RWTexture2D<float4> dst : register(u0);

cbuffer WarpCB : register(b0)
{
    float2 dst_size;
    float2 shift_uv;     // shift in uv units (already clamped by the app)
    float overscan;      // 1.0 = none, 1.01..1.02 zooms slightly to hide edges
    float mask_enabled;
    uint slice;
    float pad;
};

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;

    float2 uv = ((float2)id.xy + 0.5) / dst_size;

    // Overscan zoom around the screen centre so a shift never reveals borders.
    float2 uvz = 0.5 + (uv - 0.5) / max(overscan, 1.0);
    float2 suv = saturate(uvz - shift_uv);

    float3 warped = src.SampleLevel(lin, float3(suv, (float)slice), 0).rgb;

    float m = 0.0;
    if (mask_enabled > 0.5)
    {
        m = staticMask.Load(int3((int2)id.xy, 0));
    }

    float3 unwarped = src.Load(int4((int2)id.xy, (int)slice, 0)).rgb;
    float3 outCol = lerp(warped, unwarped, saturate(m));

    dst[id.xy] = float4(saturate(outCol), 1.0);
}
