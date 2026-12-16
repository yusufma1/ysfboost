# Max performance ("Turbo") plan: target 8-12x displayed FPS

10x does not come from one trick. It comes from stacking multipliers, each attacking a different cost:

```
displayed FPS = real FPS x frame-gen multiplier
real FPS      = native FPS x pixel-reduction gain (GPU-bound games)
```

| Layer | What it does | Typical multiplier |
|---|---|---|
| Resolution scale 0.50 (25% of pixels) | Game renders 1/4 of the pixels | 2.5-3.5x real FPS |
| Resolution scale 0.33 (11% of pixels) | Game renders 1/9 of the pixels | 4-7x real FPS |
| Frame gen 4x | 3 generated frames per real frame | 4x displayed FPS |
| Frame gen 6x / 8x | 5-7 generated frames per real frame | 6-8x displayed FPS |

Examples (GPU-bound game, native 30 fps):
- Scale 0.50 (about 3x) + 4x frame gen = 30 x 3 x 4 = **360 displayed fps (12x)**
- Scale 0.58 (about 2.3x) + 4x frame gen = 30 x 2.3 x 4 = **276 displayed fps (9x)**
- Scale 0.33 (about 5x) + 2x frame gen = **300 displayed fps (10x)**

## The Turbo preset (add to config and code)
```toml
[turbo]
enabled = true
resolution_scale = 0.50          # 0.33 for extreme mode
framegen_multiplier = 4          # up to 8
flow_resolution = "eighth"       # cheaper flow so 4x-8x stays in budget
auto_resize_game_window = true   # see below
auto_cap_to_refresh = true
```

## Features to build for Turbo

### 1. Auto-resize the game window (this is what actually cuts the game's cost)
The game only renders fewer pixels if its window is smaller.
- On enable: `SetWindowPos` the captured game window to `display_size * resolution_scale` (borderless windowed games resize their back buffer to the client size).
- For games with a fixed internal resolution option, show the exact resolution to set (`1920x1080 * 0.5 = 960x540`).
- Restore the original size on disable/exit.
- Config: `auto_resize_game_window`.

### 2. Higher frame-gen multipliers (up to 8x)
- Compute flow ONCE per real pair, reuse for all in-betweens (already the design).
- For multiplier M, generate `M-1` frames. Cost is `(M-1) x interp_ms`, so make the interp shader tiny:
  - Skip occlusion checks when `conf` is high (fast path).
  - Process 2 output pixels per thread (reduces flow/conf fetches).
  - Use R11G11B10 intermediates.
- Frames 2..M-1 can use a **cheaper warp-only path**: take the already generated mid-frame and warp it by the (scaled) flow, no second source fetch.
- Batch all in-between frames into ONE dispatch writing to a texture array (one read of A, B and flow serves all outputs).

### 3. Turbo governor (extends step 09)
Order of sacrifices when over budget, in Turbo mode:
1. Flow to 1/8 res.
2. Drop bilateral flow upsampling.
3. Interp fast path everywhere.
4. Lower multiplier by 1.
5. Lower resolution scale by 0.05.
Stay at the highest settings that meet the budget; recover upward slowly.

### 4. Bottleneck detector
Measure: game GPU time vs CPU time (compare WGC frame interval to the load on the GPU via timestamps and `GetGPUUtilization`-style counters from DXGI/PDH).
- GPU-bound: Turbo gives full upscaling gain. Keep resolution scale low.
- CPU-bound: lowering resolution does not help. Auto-switch to max frame gen multiplier and keep resolution high for quality.
Show "GPU-bound" / "CPU-bound" in the stats overlay.

### 5. Output cap and counter
- Output is shown at display refresh rate (e.g. 144 or 240 Hz). Turbo should pick the multiplier so output ~ refresh rate: `M = ceil(refresh / real_fps)`, capped at 8.
- Stats overlay shows real FPS, generated FPS, and the total multiplier versus native baseline (measured by running the game for 5 s with Boost off at the start, stored per game).

### 6. Quality guards so 10x is usable
- Per-pixel confidence fallback (already in step 06) keeps artifacts soft.
- Scene-cut detector skips generation on cuts.
- HUD static mask keeps UI crisp at high multipliers.
- RCAS sharpen strength auto-raises slightly at low resolution scale.
- Late-warp (step 07) on every output frame hides the latency of higher multipliers.

## Acceptance criteria
- On a GPU-bound test game: measured displayed FPS at Turbo is at least 8x the Boost-off baseline on a GTX 1060-class card at 1080p output (record in NOTES.md).
- Stats overlay shows the multiplier breakdown (resolution gain x framegen gain).
- Switching Turbo on/off at runtime restores the game window size and settings.
