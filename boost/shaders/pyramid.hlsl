// Single pyramid level: 2x2 box filter downsample on R16_FLOAT luma.

Texture2D<float> src : register(t0);
RWTexture2D<float> dst : register(u0);

cbuffer PyramidCB : register(b0)
{
    uint2 dst_size;
    uint2 src_size;
};

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= dst_size)) return;
    uint2 p = id.xy * 2;
    uint2 smax = src_size - 1;
    float v = src.Load(int3(min(p, smax), 0));
    v += src.Load(int3(min(p + uint2(1, 0), smax), 0));
    v += src.Load(int3(min(p + uint2(0, 1), smax), 0));
    v += src.Load(int3(min(p + uint2(1, 1), smax), 0));
    dst[id.xy] = v * 0.25;
}
