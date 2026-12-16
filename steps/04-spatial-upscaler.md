# Step 04: Spatial upscaler (the main FPS win)

## Goal
Render the game at 50-67% scale and upscale to display resolution with good edges.
Port an FSR1-style pipeline: EASU (edge-adaptive upscale) then RCAS (sharpen).

## Why this works
Game cost scales roughly with pixel count. 67% scale = 44% of the pixels, so about 1.8x FPS if GPU-bound.

## Options (do A first)
A. Port AMD FidelityFX FSR 1 (`ffx_fsr1.h`, MIT license) `FsrEasuF` and `FsrRcasF` to a compute shader.
B. Write your own: edge-directional Lanczos2 (below). Use if you want zero third-party code.

## Algorithm B in short (EASU-like)
For each output pixel `p`:
1. Map to source position `s = (p + 0.5) / scale - 0.5`; `f = frac(s)`, `i = floor(s)`.
2. Load the 4x4 luma neighbourhood around `i` (use `gather` / 16 loads into groupshared tile).
3. Compute local gradients (Sobel on the 2x2 center) to get direction `d` and edge strength `e`.
4. Build an anisotropic kernel: stretch Lanczos2 along the edge direction, narrow it across. For flat areas fall back to isotropic Lanczos2.
5. Weighted sum of the 12 nearest RGB taps with those weights. Clamp the result to min/max of the 4 center taps (prevents ringing).

## RCAS sharpen (pass 2)
Contrast-adaptive sharpening: for each pixel compare it with its 4 neighbours (cross), compute a per-pixel sharpening lobe limited so the result never clips, apply `sharpness` (config 0..1).

## Compute layout
```hlsl
// upscale_easu.hlsl (sketch)
Texture2D<float4> src : register(t0);
RWTexture2D<float4> dst : register(u0);
cbuffer CB : register(b0) { float2 srcSize; float2 dstSize; float2 invScale; float sharp; float pad; };

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= (uint2)dstSize)) return;
    float2 s = (id.xy + 0.5) * invScale - 0.5;
    // ... 4x4 gather, direction, kernel, weights ...
    dst[id.xy] = float4(color, 1);
}
```
Dispatch `ceil(dstW/8) x ceil(dstH/8)`.

## Presets
| Preset | Scale (render / display) |
|---|---|
| Quality | 0.77 |
| Balanced | 0.67 |
| Performance | 0.58 |
| Ultra Perf | 0.50 |
| Turbo | 0.40 |
| Turbo Extreme | 0.33 |

## Acceptance criteria
- Side-by-side with bilinear shows clearly cleaner edges and text.
- Pass time: under 1.5 ms at 1080p output on GTX 1060 (record in NOTES.md).
- Sharpness slider works without halos at default value.
