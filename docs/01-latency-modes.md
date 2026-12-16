# Latency modes (read this before step 04)

Language: everything is Rust (see AGENTS.md). Shaders are HLSL called from Rust.

Lossless Scaling adds delay because it (a) captures the finished frame from outside the game, (b) waits for the next real frame before it can interpolate, and (c) has no input-aware step. Boost attacks each of these.

## Where delay comes from, and the fix
| Source of delay | Lossless-style tool | Boost fix | Step |
|---|---|---|---|
| Capture hop (~1 frame) | WGC capture | In-process hook reads the game's backbuffer directly, no capture | 13 |
| Waiting for the next real frame (interpolation) | Yes, always | **Extrapolation mode**: predict the next frame from past frames, never wait | 06 |
| Game render queue | Not touched | Pace the game's Present from the hook (Reflex 1 equivalent) | 08, 13 |
| Old picture on screen | Not touched | Late-warp with newest mouse input (Reflex 2 equivalent) | 07 |
| Upscaler | Spatial, adds no delay | Same, adds no delay (about 1 ms of GPU time) | 04 |

## The three modes to ship
1. **Zero-delay mode (default for competitive games)**
   Upscaler only (step 04) + pacing (08) + late-warp (07), running through the in-process hook (13) where anti-cheat allows it.
   No frame generation. Upscaling adds no waiting, so latency is lower than native when the FPS gain shortens the game's own frame time.
2. **Extrapolation frame gen (no added delay, lower quality)**
   Shows a predicted frame (B plus half a step of motion) immediately when B arrives instead of waiting for C.
   Artifacts appear on sudden direction changes; late-warp and the confidence fallback hide most of them.
3. **Interpolation frame gen (best quality, adds about 1 source frame)**
   For single-player and slow-paced games. Same as Lossless Scaling, but with late-warp pulling some latency back.

Config key: `latency.mode = "zero" | "extrapolate" | "interpolate"`.

## Honest expectation
A DLSS-style "no delay" result is only possible with modes 1 and 2. Any true interpolation (mode 3, and DLSS Frame Generation itself) needs the next real frame first, so it always adds delay; Nvidia hides it with Reflex, and Boost hides it with late-warp.
