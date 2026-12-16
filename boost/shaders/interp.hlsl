// Batched motion-compensated interpolation. One dispatch writes all M-1
// in-between frames into the output texture array (id.z selects the slice).

Texture2DArray<float4> texA : register(t0); // upscaled previous frame (slice 0)
Texture2DArray<float4> texB : register(t1); // upscaled current frame  (slice 1)
Texture2D<int2> flow : register(t2);        // quarter-res pixels
Texture2D<float> conf : register(t3);
Texture2D<float> staticMask : register(t4);
SamplerState lin : register(s0);
RWTexture2DArray<float4> outFrames : register(u0);

cbuffer InterpCB : register(b0)
{
    float2 dst_size;
    float2 flow_size;
    float2 flow_scale; // converts flow pixels to uv displacement
    uint multiplier;
    uint mode;
    uint slice_a;
    uint slice_b;
    float2 pad;
};

float2 loadFlow(int2 p)
{
    int2 pm = clamp(p, int2(0, 0), (int2)flow_size - 1);
    return (float2)flow.Load(int3(pm, 0));
}

float2 sampleFlow(float2 uv)
{
    float2 p = uv * flow_size - 0.5;
    float2 fl = floor(p);
    float2 t = p - fl;
    int2 i0 = (int2)fl;
    float2 f00 = loadFlow(i0);
    float2 f10 = loadFlow(i0 + int2(1, 0));
    float2 f01 = loadFlow(i0 + int2(0, 1));
    float2 f11 = loadFlow(i0 + int2(1, 1));
    return lerp(lerp(f00, f10, t.x), lerp(f01, f11, t.x), t.y);
}

float2 clampUv(float2 uv)
{
    return saturate(uv);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;
    uint slice = id.z; // 0 .. multiplier-2
    if (slice + 1 >= multiplier) return;

    float t = (float)(slice + 1) / (float)multiplier;
    float2 uv = ((float2)id.xy + 0.5) / dst_size;

    float2 fq = sampleFlow(uv);
    float2 f = fq * flow_scale; // uv displacement A -> B

    float3 colA = texA.SampleLevel(lin, float3(clampUv(uv - t * f), (float)slice_a), 0).rgb;
    float3 colB = texB.SampleLevel(lin, float3(clampUv(uv + (1.0 - t) * f), (float)slice_b), 0).rgb;
    float3 blend = lerp(colA, colB, t);

    float3 safeA = texA.SampleLevel(lin, float3(uv, (float)slice_a), 0).rgb;
    float3 safeB = texB.SampleLevel(lin, float3(uv, (float)slice_b), 0).rgb;
    float3 safe = lerp(safeA, safeB, t);

    float confv = conf.Load(int3(clamp((int2)(uv * flow_size), int2(0, 0), (int2)flow_size - 1), 0));
    float3 outCol = lerp(safe, blend, saturate(confv));

    // HUD / static UI stays rock solid: copy from the real frame untouched.
    float m = staticMask.Load(int3((int2)id.xy, 0));
    outCol = lerp(outCol, safeB, saturate(m));

    outFrames[int3((int2)id.xy, (int)slice)] = float4(saturate(outCol), 1.0);
}
