# Step 12: Testing and benchmarks

## 1. Synthetic test scene (`tools/testscene`)
Small Rust D3D11 app: scrolling checkerboard, rotating sprites, a fixed HUD, a "camera" driven by the mouse. Known motion lets you verify flow and the warp numerically.
Unit tests: feed two generated frames with a known shift (e.g. 7 px right) and assert the flow median is 7 +/- 0.3 px.

## 2. Frame-gen ground truth
1. Record a 120 fps clip of a real game (lossless, OBS).
2. Drop every other frame, feed the 60 fps result to the interpolator offline (`boost-app --offline in.mp4`).
3. Compare generated frames to the dropped real ones: PSNR, SSIM, and LPIPS if you have Python handy.
4. Track results per commit in `benchmarks/framegen.csv`. Regressions fail CI.

## 3. Upscaler quality
- Downscale a 1080p screenshot set to 720p, upscale with Boost, compare with the original (PSNR, SSIM).
- Compare vs bilinear and vs FSR1 reference output.

## 4. Latency measurement
Software: log capture-to-present time per frame (step 08).
End to end (click to photon), pick one:
- Phone camera at 240 fps filming the mouse button and the monitor; count frames from click to muzzle flash.
- A cheap photodiode + microcontroller + USB mouse trigger (Arduino) if you want exact numbers.
- NVIDIA LDAT / any commercial latency tester if available.
Run 100 samples for each of: Boost off, upscale only, +frame gen, +late warp. Report mean and p95 in `benchmarks/latency.md`.

**Calibrating `game_latency_ms`**: with the test scene, vary the setting while panning and pick the value where the picture shows no overshoot or lag on a stop.

## 5. Soak and compatibility
- Run each target game 30 minutes: no leaks (VRAM stable), no capture stalls.
- Alt-tab, resolution change, monitor unplug, HDR toggle, game crash/restart: Boost must recover without restart.
- Matrix: GTX 1050, 1060, 1080 Ti; Intel and AMD iGPU (sanity); Windows 10 22H2 and 11.

## Acceptance criteria
- Flow unit tests pass in CI.
- Framegen benchmark baseline recorded.
- Latency table filled in with real numbers.
