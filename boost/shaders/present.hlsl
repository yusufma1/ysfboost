// Final present: fullscreen triangle VS + bilinear blit with letterbox rect and
// optional software cursor (when the game hides the hardware cursor).

Texture2D<float4> src : register(t0);
SamplerState lin : register(s0);

cbuffer PresentCB : register(b0)
{
    float2 dst_size;
    float2 src_size;
    float4 src_rect;      // uv rect of the picture inside the overlay
    float2 cursor_pos;    // pixels in overlay space
    float cursor_visible;
    float pad;
};

struct VSOut
{
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID)
{
    float2 uv = float2((id << 1) & 2, id & 2);
    VSOut o;
    o.uv = uv;
    o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return o;
}

float4 ps_main(VSOut i) : SV_Target
{
    float2 uv = lerp(src_rect.xy, src_rect.zw, i.uv);
    float3 col = src.SampleLevel(lin, uv, 0).rgb;

    if (cursor_visible > 0.5)
    {
        // Simple arrow cursor (tip at cursor_pos, pointing up-left).
        float2 p = i.uv * dst_size - cursor_pos;
        bool body = (p.x >= 0.0 && p.x <= 12.0 && p.y >= 0.0 && p.y <= 18.0 && (p.x * 1.5 + p.y >= 0.0) && (p.x <= p.y * 0.7 + 2.0));
        bool tail = (p.x >= 5.0 && p.x <= 9.0 && p.y >= 14.0 && p.y <= 21.0);
        if (body || tail)
        {
            col = float3(1.0, 1.0, 1.0);
        }
        float2 q = p - float2(1.0, 1.0);
        bool inner = (q.x >= 0.0 && q.x <= 9.0 && q.y >= 0.0 && q.y <= 14.0 && (q.x * 1.5 + q.y >= 0.0) && (q.x <= q.y * 0.7 + 1.5));
        if (inner)
        {
            col = float3(0.05, 0.05, 0.05);
        }
    }

    return float4(col, 1.0);
}
