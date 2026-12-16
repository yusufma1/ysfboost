# Step 07: Late warp (Reflex 2 "Frame Warp" style)

## Idea
At the last moment before presenting, look at how far the mouse has moved since the frame we are about to show was captured, and shift the image by that amount. In a first-person game, camera rotation is mostly a screen-space translation, so this makes aiming feel immediate even though the picture is a bit old.

## Inputs
- Raw mouse deltas with QPC timestamps (input thread).
- For each frame: `mouse_cum_at_capture` (cumulative counts at the capture instant).
- `game_latency_ms`: how old the camera in a captured frame already is (default 25 ms, tunable per game, step 12 shows how to measure).

## Tasks
1. **Raw input** (`boost-input`): register a raw mouse device (usage page 0x01, usage 0x02) with `RIDEV_INPUTSINK` so deltas arrive even when the game has focus. Accumulate `cum_x`, `cum_y` (i64) in a lock-free ring of `(qpc, cum_x, cum_y)`. Query function `cum_at(qpc)` with linear interpolation.
2. **Per-frame offset**: at present time `Tp`, for a frame with capture time `Tc`:
   `delta = cum_at(Tp) - cum_at(Tc - game_latency)`.
3. **Counts to pixels**: `shift_px = delta * px_per_count`. Get `px_per_count` automatically:
   - Keep a rolling regression between mouse deltas over the last ~1 s and the dominant (median) flow vector of the frame pairs from step 05.
   - Store the result per game in `config.toml` and refine continuously when the mouse moves fast.
   - Manual override slider as fallback.
4. **Better projection (optional)**: convert to angles with `hfov`, shift = `f * tan(delta_yaw)` where `f = (W/2)/tan(hfov/2)`. Gives correct results at wide FOV edges.
5. **Warp shader** (`warp.hlsl`): sample the frame at `uv - shift / size`.
   - Edge fill: clamp to edge, then blend a blurred copy of the border over the last ~8 px. Overscan option: zoom by 1-2% so the edge is never visible.
   - **HUD protection**: composite the unwarped pixels where the static mask is set (crosshair, health, ammo stay fixed).
6. **When to disable**:
   - Cursor visible (menus): `GetCursorInfo` shows `CURSOR_SHOWING`. Off.
   - Large mouse delta (flick over about 25% of the screen) clamps the shift.
   - Scene cut or loading. Off.
7. Also warp interpolated frames: they are already "in the future" by `t`, so use `Tc + t * source_interval` for their capture time.

## Cost
One extra full-screen sample per pixel: under 0.5 ms at 1080p on any target GPU.

## Acceptance criteria
- Debug overlay shows applied shift in px per frame and the px_per_count estimate converging within 2 seconds of moving the mouse.
- Visual: with warp on, a fast flick feels more immediate; HUD does not move; no visible edge garbage.
- Toggle hotkey for warp on/off to A/B test.
