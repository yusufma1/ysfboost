// Extrapolation frame generation: never waits for the future frame.
// Pushes the newest real frame B forward along the measured flow, shrinks the
// push where motion direction changed relative to the previous pair, and falls
// back to B where confidence is low.

Texture2DArray<float4> texB : register(t0); // upscaled current frame (slice 1)
Texture2D<int2> flow : register(t1);        // quarter-res pixels (A -> B)
Texture2D<int2> prevFlow : register(t2);    // quarter-res pixels (prev -> A)
Texture2D<float> conf : register(t3);
Texture2D<float> staticMask : register(t4);
SamplerState lin : register(s0);
RWTexture2DArray<float4> outFrames : register(u0);

cbuffer ExtrapCB : register(b0)
{
    float2 dst_size;
    float2 flow_size;
    float2 flow_scale;
    uint multiplier;
    uint mode;
    uint slice_a;
    uint slice_b;
    float2 pad;
};

float2 loadFlow(Texture2D<int2> f, int2 p)
{
    int2 pm = clamp(p, int2(0, 0), (int2)flow_size - 1);
    return (float2)f.Load(int3(pm, 0));
}

float2 sampleFlow(Texture2D<int2> f, float2 uv)
{
    float2 p = uv * flow_size - 0.5;
    float2 fl = floor(p);
    float2 t = p - fl;
    int2 i0 = (int2)fl;
    float2 f00 = loadFlow(f, i0);
    float2 f10 = loadFlow(f, i0 + int2(1, 0));
    float2 f01 = loadFlow(f, i0 + int2(0, 1));
    float2 f11 = loadFlow(f, i0 + int2(1, 1));
    return lerp(lerp(f00, f10, t.x), lerp(f01, f11, t.x), t.y);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;
    uint slice = id.z;
    if (slice + 1 >= multiplier) return;

    // Generated frame times after B: t = k/M for k = 1..M-1.
    float t = (float)(slice + 1) / (float)multiplier;
    float2 uv = ((float2)id.xy + 0.5) / dst_size;

    float2 f = sampleFlow(flow, uv) * flow_scale;
    float2 fp = sampleFlow(prevFlow, uv) * flow_scale;

    // Direction-change guard: shrink the extrapolation distance toward 0 when
    // the new flow disagrees with the previous pair's flow.
    float lenF = length(f);
    float lenP = length(fp);
    float agree = 1.0;
    if (lenF > 1e-6 && lenP > 1e-6)
    {
        agree = saturate(dot(f, fp) / (lenF * lenP));
    }
    float shrink = lerp(0.25, 1.0, agree);
    // Also clamp large motion (scene cut / teleport) to a safe push.
    float maxPush = 0.05;
    float pushLen = min(lenF * t * shrink, maxPush);
    float2 push = (lenF > 1e-6) ? normalize(f) * pushLen : float2(0.0, 0.0);

    float3 baseCol = texB.SampleLevel(lin, float3(uv, (float)slice_b), 0).rgb;
    float3 pushed = texB.SampleLevel(lin, float3(saturate(uv - push), (float)slice_b), 0).rgb;

    float confv = conf.Load(int3(clamp((int2)(uv * flow_size), int2(0, 0), (int2)flow_size - 1), 0));
    float3 outCol = lerp(baseCol, pushed, saturate(confv));

    float m = staticMask.Load(int3((int2)id.xy, 0));
    outCol = lerp(outCol, baseCol, saturate(m));

    outFrames[int3((int2)id.xy, (int)slice)] = float4(saturate(outCol), 1.0);
}
