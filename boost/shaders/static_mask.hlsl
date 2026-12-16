// Static HUD / UI mask. A pixel is a static-UI candidate when the upscaled
// previous and current frames are nearly identical and optical flow is ~0.
// Hysteresis accumulates persistent static pixels and decays when motion starts.

Texture2DArray<float4> texA : register(t0);
Texture2DArray<float4> texB : register(t1);
Texture2D<int2> flow : register(t2);
Texture2D<float> prevMask : register(t3);
SamplerState PointClamp : register(s0);
RWTexture2D<float> outMask : register(u0);

cbuffer MaskCB : register(b0)
{
    float2 dst_size;
    float2 flow_size;
    float2 flow_scale;
    float luma_eps;
    float flow_eps;
    uint slice_a;
    uint slice_b;
    float2 pad;
};

float luma(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

float2 loadFlow(int2 p)
{
    int2 pm = clamp(p, int2(0, 0), (int2)flow_size - 1);
    return (float2)flow.Load(int3(pm, 0));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;

    float2 uv = ((float2)id.xy + 0.5) / dst_size;
    float3 a = texA.SampleLevel(PointClamp, float3(uv, (float)slice_a), 0).rgb;
    float3 b = texB.SampleLevel(PointClamp, float3(uv, (float)slice_b), 0).rgb;

    float diff = abs(luma(a) - luma(b));

    // Max flow magnitude in a small neighbourhood (so UI next to motion does not lock).
    int2 fp = (int2)(uv * flow_size);
    float fmax = 0.0;
    [unroll]
    for (int y = -1; y <= 1; y++)
    {
        [unroll]
        for (int x = -1; x <= 1; x++)
        {
            fmax = max(fmax, length(loadFlow(fp + int2(x, y)) * flow_scale));
        }
    }

    float candidate = (diff < luma_eps && fmax < flow_eps) ? 1.0 : 0.0;
    float prev = prevMask.Load(int3((int2)id.xy, 0));
    float m = (candidate > 0.5) ? min(1.0, prev + 0.10) : max(0.0, prev - 0.25);
    outMask[id.xy] = m;
}
