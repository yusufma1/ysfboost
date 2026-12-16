// Debug views: 0 = off (unused), 1 = flow HSV (hue = direction, value = magnitude),
// 2 = confidence, 3 = static mask.

Texture2D<int2> flow : register(t0);
Texture2D<float> conf : register(t1);
Texture2D<float> staticMask : register(t2);
RWTexture2D<float4> dst : register(u0);

cbuffer DebugCB : register(b0)
{
    float2 dst_size;
    float2 flow_size;
    uint mode;
    float mag_scale;
    float2 pad;
};

float3 hsv2rgb(float h, float s, float v)
{
    float3 p = abs(frac(float3(h, h + 1.0 / 3.0, h + 2.0 / 3.0)) * 6.0 - 3.0);
    return v * lerp(float3(1.0, 1.0, 1.0), saturate(p - 1.0), s);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;

    float2 uv = ((float2)id.xy + 0.5) / dst_size;
    int2 fp = clamp((int2)(uv * flow_size), int2(0, 0), (int2)flow_size - 1);

    float3 col = 0.0;
    if (mode == 1)
    {
        float2 f = (float2)flow.Load(int3(fp, 0));
        float mag = length(f);
        float hue = atan2(f.y, f.x) / 6.2831853 + 0.5;
        float val = saturate(mag * mag_scale);
        col = (mag < 0.01) ? float3(0.0, 0.0, 0.0) : hsv2rgb(hue, 1.0, val);
    }
    else if (mode == 2)
    {
        float c = conf.Load(int3(fp, 0));
        col = float3(c, c, c);
    }
    else if (mode == 3)
    {
        float m = staticMask.Load(int3((int2)id.xy, 0));
        col = float3(m, m, m);
    }

    dst[id.xy] = float4(col, 1.0);
}
