# Turbo Zero: Turbo with no added delay

Goal: keep the Turbo FPS multipliers but add no waiting. Latency should be equal to or lower than running the game natively.

## Recipe (every piece is required)
| Piece | Why it removes delay | Where |
|---|---|---|
| Resolution scale 0.40-0.58 | Real FPS goes up 2-4x, so the game's own frame time and render queue shrink. This alone often makes latency LOWER than native. | step 04, docs/02 |
| Extrapolation frame gen (no interpolation) | Never waits for the next real frame. Frame B is shown immediately, in-between frames are predicted forward from A and B. | step 06 |
| In-process hook (single-player / no anti-cheat) | Removes the capture hop (about 1 frame). | step 13 |
| Pacing from inside the hook | Empties the game's render queue (Reflex 1 equivalent). | step 08, 13 |
| Late-warp on EVERY output frame | Each shown frame, real or generated, is shifted by the newest mouse input. | step 07 |

Config:
```toml
[turbo]
enabled = true
latency_mode = "zero"       # extrapolate + late-warp on all frames, no interpolation waiting
resolution_scale = 0.50
framegen_multiplier = 4
use_hook = true             # falls back to capture if hook unavailable
```

## New technique: input-driven extrapolation
Extrapolating the whole picture from optical flow guesses the player's camera too. But we already know where the camera went: the mouse tells us.
Split each generated frame into two parts:
1. **Camera motion** (global): taken from the real mouse deltas (step 07 calibration, px per count). This part is not a guess, it is measured.
2. **Object motion** (local): flow minus the global camera motion. Only this residual is predicted, and it is small and usually smooth.
```
F_total   = flow(A->B)                       // per pixel
F_camera  = mouse_delta_to_pixels(...)       // global, from input
F_object  = F_total - F_camera_at_capture    // residual
out(uv)   = B.Sample(uv - t*F_object - shift_from_latest_mouse)
```
Result: camera movement (the thing you feel most) is always up to date and exact; only enemies/objects are predicted.

## Keep extrapolation errors small
- Predict only a short distance: with multiplier M, each generated frame is at most `1/M` of a source interval ahead of the last real data.
- Direction-change guard: if `F(A->B)` disagrees with `F(prev->A)`, shrink `t` toward 0 for that block.
- Confidence fallback to B (never to a blend with the future, there is no future frame).
- HUD static mask copies UI pixels unchanged.
- Scene-cut detector: show B, no prediction.

## Governor rules for Turbo Zero
Never trade latency for speed. When over budget reduce, in order: flow resolution, bilateral upsampling, multiplier, resolution scale. Never enable interpolation mode automatically.

## Acceptance criteria
- Latency test (step 12 method): Turbo Zero click-to-photon is within +1 ms of Boost-off at the same scene, or lower.
- Stats overlay shows "latency mode: zero", real fps, displayed fps, and capture-to-present ms.
- Camera pans show no overshoot or lag (check with the test scene).
- Object-direction changes show only small soft artifacts.
