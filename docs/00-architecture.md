# Architecture

## Big picture
```
 Game (windowed/borderless, rendered at LOW res, e.g. 1280x720)
        |  Windows Graphics Capture (zero-copy D3D11 texture, ~1 frame latency)
        v
 [Capture thread] --> ring buffer of N=3 frame slots {texture, qpc_timestamp, mouse_pos_at_capture}
        v
 [GPU thread]
   1. luma + pyramid of new frame B
   2. optical flow  prev A -> B
   3. spatial upscale A and B to display res (EASU + RCAS)
   4. for k in 1..M-1: interpolate frame at t=k/M between A and B
        v
 [Present thread]  (paced to display)
   for each output frame (interpolated or real):
       late-warp using newest mouse delta  ->  present (flip model, waitable)
        ^
 [Input thread] raw mouse deltas with QPC timestamps (never blocked by GPU work)
```
Overlay window: borderless, topmost, WS_EX_TRANSPARENT | WS_EX_NOACTIVATE (click-through, game keeps focus and receives input).
The game runs windowed/borderless at a lower resolution than the display; Boost shows it scaled to full display size.

## Design decisions (keep these)
1. D3D11 + HLSL, not wgpu: capture gives a D3D11 texture directly, so there is no interop or copy.
2. Interpolation needs two real frames (A and B). Output runs about one source frame behind the game.
   The late-warp step (07) exists to claw that back: it shifts every presented frame by the mouse movement that happened after the frame was captured.
3. Heavy work (flow, interpolation) happens as soon as a source frame arrives. The cheap final pass (warp + present) is scheduled as late as possible before vblank so it reads the freshest input.
4. Flow is computed at 1/4 resolution. Upscaling is done on color only. The two never block each other.
5. Everything is configurable per game (scale factor, frame-gen multiplier, warp on/off) through `config.toml`.

## Timeline for one source frame (60 fps source, 120 fps output)
```
t0        frame B captured
t0+0.5ms  flow(A->B) + upscale B           (GPU)
t0+2ms    interp(A,B,0.5) ready
t0+?      present interp frame (late-warped)
t0+8.3ms  present B (late-warped)
```

## Threads
| Thread | Priority | Job |
|---|---|---|
| capture | above normal | WGC callbacks, push to ring buffer |
| input | time critical | Raw Input, accumulate deltas with QPC |
| gpu | high | encode compute passes |
| present | time critical | wait on swap chain, final warp pass, Present |

Use MMCSS (`AvSetMmThreadCharacteristicsW("Games")`) and a 1 ms timer resolution.
