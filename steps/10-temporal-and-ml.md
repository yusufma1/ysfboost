# Step 10: Quality boosters (optional)

## A. Temporal stabilisation (cheap, do first)
There is no sub-pixel jitter from the game, so we cannot recover new detail like real DLSS, but we can remove shimmer and aliasing crawl:
1. Reproject the previous *output* frame to the current one using the flow from step 05 (upsampled).
2. Clamp the reprojected color to the min/max of the current frame's 3x3 neighbourhood (prevents ghosting).
3. Blend: `out = lerp(current, history, 0.7 * conf)`. Lower the blend when flow is large.
Disable on scene cuts.

**Natural jitter trick (experimental)**: when the camera moves slowly, consecutive frames sample slightly different sub-pixel positions. If global motion is fractional (e.g. 0.3 px), accumulating history adds real detail. Gate this by "motion is low and smooth" and measure with step 12 PSNR tests.

## B. Tiny CNN upscaler (stretch goal)
Replace EASU with a small learned network, trained once offline, run in compute shaders.

1. **Architecture** (ESPCN/FSRCNN-like, luma only):
   - Input: Y channel (and bilinear-upscaled chroma).
   - conv3x3 (1 to 16) + ReLU, conv3x3 (16 to 16) + ReLU, conv3x3 (16 to s*s) then pixel-shuffle (s = scale).
   - Under 10k parameters.
2. **Training** (separate `training/` folder, Python + PyTorch, not part of the Rust build):
   - Data: DIV2K plus your own game screenshots. Downscale to make LR/HR pairs using the same filter a game would use (bilinear/area).
   - Loss: L1 + small edge-aware term. Train 100-200 epochs, export weights as raw f32.
3. **Inference in HLSL**:
   - Load weights into a `StructuredBuffer<float>` (or constant buffer).
   - Tile the input into groupshared with apron; compute the three layers in one dispatch keeping the 16-channel intermediate in groupshared if it fits (16 ch x 10x10 floats = 6.4 KB, fine).
4. **Keep it only if** it beats EASU+RCAS on PSNR/SSIM on a held-out set AND stays under 2.0 ms at 1080p output on GTX 1060. Otherwise ship EASU.

## Acceptance criteria
- Temporal stabilisation toggle visibly reduces edge crawl, no ghost trails behind a moving object.
- If the CNN is built: benchmark table (PSNR, SSIM, ms) in NOTES.md versus EASU+RCAS.
