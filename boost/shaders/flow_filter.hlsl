// 3x3 median filter on the flow grid + confidence from forward/backward
// consistency and SAD. Outputs final flow (RG16_SINT, quarter-res pixels) and
// confidence (R8_UNORM).

Texture2D<int2> flowAb : register(t0);
Texture2D<int2> flowBa : register(t1);
Texture2D<float> sadAb : register(t2);
RWTexture2D<int2> outFlow : register(u0);
RWTexture2D<float> outConf : register(u1);

cbuffer FilterCB : register(b0)
{
    uint2 dim;
    float sad_scale;
    float pad;
};

int median9(int v[9])
{
    // Simple insertion sort of 9 values.
    for (int i = 1; i < 9; i++)
    {
        int key = v[i];
        int j = i - 1;
        while (j >= 0 && v[j] > key)
        {
            v[j + 1] = v[j];
            j--;
        }
        v[j + 1] = key;
    }
    return v[4];
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= dim)) return;

    int2 imax = (int2)dim - 1;
    int2 p = (int2)id.xy;

    int vx[9];
    int vy[9];
    int n = 0;
    [unroll]
    for (int y = -1; y <= 1; y++)
    {
        [unroll]
        for (int x = -1; x <= 1; x++)
        {
            int2 q = clamp(p + int2(x, y), int2(0, 0), imax);
            int2 f = flowAb.Load(int3(q, 0));
            vx[n] = f.x;
            vy[n] = f.y;
            n++;
        }
    }
    int2 med = int2(median9(vx), median9(vy));

    // Backward-flow consistency: look up F(B->A) at the cell the forward flow
    // points to (flow vector is in L1 pixels; one flow cell = 8 L1 pixels).
    int2 backPos = clamp(p + (int2)round((float2)med * 0.125), int2(0, 0), imax);
    int2 back = flowBa.Load(int3(backPos, 0));
    float consistency = length((float2)(med + back)); // pixels at L1 res

    float confConsistency = saturate(1.0 - (consistency - 0.5) / 1.5);
    float sadAvg = sadAb.Load(int3(p, 0));
    float confSad = saturate(1.0 - sadAvg * sad_scale);
    float conf = confConsistency * confSad;

    outFlow[id.xy] = med;
    outConf[id.xy] = conf;
}
