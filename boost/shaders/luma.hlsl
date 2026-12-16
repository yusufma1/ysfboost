// Luma extraction + 2x2 box downscale. Output is half-resolution R16_FLOAT.

Texture2D<float4> src : register(t0);
RWTexture2D<float> dst : register(u0);

cbuffer LumaCB : register(b0)
{
    uint2 dst_size;
    uint2 src_size;
};

float luma(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= dst_size)) return;
    uint2 p = id.xy * 2;
    uint2 smax = (uint2)(src_size - 1);
    uint2 p1 = min(p + uint2(1, 0), smax);
    uint2 p2 = min(p + uint2(0, 1), smax);
    uint2 p3 = min(p + uint2(1, 1), smax);
    float l = luma(src.Load(int3(p, 0)).rgb);
    l += luma(src.Load(int3(p1, 0)).rgb);
    l += luma(src.Load(int3(p2, 0)).rgb);
    l += luma(src.Load(int3(p3, 0)).rgb);
    dst[id.xy] = l * 0.25;
}
