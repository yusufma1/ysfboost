// Stats overlay: textured quads (tiny bitmap font + solid blocks) blended over
// the final image. Vertex layout: float2 pos (pixels), float2 uv, float4 color.

cbuffer OverlayCB : register(b0)
{
    float2 screen_size;
    float2 pad;
};

struct VSIn
{
    float2 pos : POSITION;
    float2 uv : TEXCOORD0;
    float4 col : COLOR0;
};

struct VSOut
{
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
    float4 col : COLOR0;
};

VSOut vs_main(VSIn v)
{
    VSOut o;
    o.pos = float4(v.pos.x / screen_size.x * 2.0 - 1.0,
                   1.0 - v.pos.y / screen_size.y * 2.0,
                   0.0, 1.0);
    o.uv = v.uv;
    o.col = v.col;
    return o;
}

Texture2D<float> atlas : register(t0);
SamplerState pointClamp : register(s0);

float4 ps_main(VSOut i) : SV_Target
{
    float a = atlas.SampleLevel(pointClamp, i.uv, 0);
    return float4(i.col.rgb, i.col.a * a);
}
