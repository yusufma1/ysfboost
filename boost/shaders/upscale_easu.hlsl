// Edge-adaptive spatial upscaler (EASU-style). Port/derivation of the algorithm
// described in steps/04-spatial-upscaler.md (Option B, clean-room implementation).

Texture2D<float4> src : register(t0);
RWTexture2DArray<float4> dst : register(u0);

cbuffer UpscaleCB : register(b0)
{
    float2 src_size;
    float2 dst_size;
    float2 inv_scale; // src / dst
    float sharpness;
    uint slice;
};

float luma(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

float lanczos2(float x)
{
    x = abs(x);
    if (x < 1e-5) return 1.0;
    if (x >= 2.0) return 0.0;
    const float pi = 3.14159265358979323846;
    return (sin(pi * x) / (pi * x)) * (sin(pi * x * 0.5) / (pi * x * 0.5));
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dst_size)) return;

    int sw = (int)src_size.x;
    int sh = (int)src_size.y;

    float2 uv = ((float2)id.xy + 0.5) / dst_size;
    float2 spos = uv * src_size - 0.5;
    int2 i0 = (int2)floor(spos);
    float2 f = spos - (float2)i0;

    // 4x4 neighbourhood centred on the source pixel containing the output sample.
    float3 c[16];
    float l[16];
    [unroll]
    for (int y = 0; y < 4; y++)
    {
        [unroll]
        for (int x = 0; x < 4; x++)
        {
            int2 p = i0 + int2(x - 1, y - 1);
            p = clamp(p, int2(0, 0), int2(sw - 1, sh - 1));
            float3 col = src.Load(int3(p, 0)).rgb;
            c[y * 4 + x] = col;
            l[y * 4 + x] = luma(col);
        }
    }

    // Sobel gradients at the 2x2 centre (indices 1..2, 1..2).
    float gx = 0.0;
    float gy = 0.0;
    [unroll]
    for (int yy = 0; yy < 3; yy++)
    {
        [unroll]
        for (int xx = 0; xx < 3; xx++)
        {
            // 3x3 window starting at neighbourhood (1,1).
            float v = l[(yy + 1) * 4 + (xx + 1)];
            float sx = (float)xx - 1.0;
            float sy = (float)yy - 1.0;
            gx += v * sx * ((xx == 1) ? 2.0 : 1.0);
            gy += v * sy * ((yy == 1) ? 2.0 : 1.0);
        }
    }
    float2 grad = float2(gx, gy);
    float glen = length(grad);
    float aniso = saturate(glen * 2.0);

    float2 normal = (glen > 1e-5) ? grad / glen : float2(0.0, 1.0);
    float2 tangent = float2(-normal.y, normal.x);

    // Stretch the kernel along the edge, narrow it across the edge.
    float stretch = 1.0 + 2.5 * aniso;
    float narrow = 1.0 / (1.0 + 2.0 * aniso);

    float3 sum = 0.0;
    float wsum = 0.0;
    [unroll]
    for (int y = 0; y < 4; y++)
    {
        [unroll]
        for (int x = 0; x < 4; x++)
        {
            float2 d = float2((float)(x - 1), (float)(y - 1)) - f;
            float dt = dot(d, tangent) / stretch;
            float dn = dot(d, normal) / narrow;
            float w = lanczos2(dt) * lanczos2(dn);
            sum += c[y * 4 + x] * w;
            wsum += w;
        }
    }
    float3 col = (wsum > 1e-5) ? sum / wsum : 0.0;

    // Clamp to the min/max of the four centre taps to avoid ringing.
    float3 mn = min(min(c[5], c[6]), min(c[9], c[10]));
    float3 mx = max(max(c[5], c[6]), max(c[9], c[10]));
    col = clamp(col, mn, mx);

    dst[int3((int2)id.xy, (int)slice)] = float4(saturate(col), 1.0);
}
