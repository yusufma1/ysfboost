# Step 09: Optimisation for GTX 10xx

## Facts about Pascal you must design for
- No Tensor Cores, no fast fp16 on GP104/GP106/GP107. Use `f32` everywhere.
- Memory bandwidth is the usual bottleneck (GTX 1050: 112 GB/s). Fewer bytes per pixel wins.
- Wave size 32. Use thread groups of 64 or 128 threads (8x8 or 16x8).
- 2 GB / 3 GB cards exist. Keep total VRAM use for Boost under 300 MB at 1080p.

## Checklist
1. **Formats**: luma in R8 or R16_FLOAT; flow in RG16_SINT; color intermediates in R11G11B10_FLOAT instead of RGBA16F when possible.
2. **Tiling**: every filter loads its neighbourhood into `groupshared` once (e.g. 10x10 for an 8x8 tile with 1 px apron) instead of re-sampling.
3. **Flow resolution**: quarter-res by default; adaptive to 1/8 when over budget.
4. **Merge passes** that share a read (luma extraction can happen inside the upscale pass).
5. **No dependent texture reads in long chains**; compute addresses first, then load.
6. **Avoid `[loop]` with divergent exits** in SAD search; fixed counts unroll well.
7. **Fast path for static frames**: if frames are identical (game paused / menu), skip flow and interp.
8. **Resource lifetime**: all textures/UAVs/SRVs created once; bind sets precreated.
9. **Async**: D3D11 has no async compute, so order the passes to keep the GPU busy: run flow for (A,B) right after upscaling B, interp passes after, then present.

## Dynamic quality governor
Measure total Boost GPU time per source frame via timestamps. Targets:
| GPU | Budget (ms per source frame) |
|---|---|
| GTX 1050 | 6 |
| GTX 1060 | 4 |
| GTX 1080 / Ti | 2.5 |

If above budget for 30 frames: step down in this order:
1. Flow 1/4 to 1/8 resolution.
2. Disable bilateral flow upsampling.
3. Reduce block-search radius.
4. Frame gen multiplier 3x to 2x.
5. Upscale preset one tier lower.
If below 60% of budget for 120 frames: step back up.

## Profiling
- Per-pass ms in the stats overlay (already required by AGENTS.md).
- Use RenderDoc for pass bandwidth, NVIDIA Nsight Graphics for occupancy and cache hit rates.
- Record numbers per GPU in `NOTES.md`.

## Acceptance criteria
- GTX 1050 (or equivalent low-end card): 720p to 1080p upscale + 2x frame gen within budget, governor stable (no oscillation).
- VRAM use reported in stats overlay under 300 MB at 1080p.
