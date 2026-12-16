# Step 08: Frame pacing and latency

## Goal
Even frame delivery and the lowest possible time between input and photons.

## Swap chain
- Flip model, `FRAME_LATENCY_WAITABLE_OBJECT`, `SetMaximumFrameLatency(1)`.
- Wait on `GetFrameLatencyWaitableObject()` at the top of the present loop.
- `ALLOW_TEARING` + `Present(0, ALLOW_TEARING)` when VRR/uncapped; otherwise `Present(1,0)`.

## Present thread loop (late-start scheduling)
```
loop {
    wait(swapchain_waitable)
    let next_vblank = predict_next_vblank();       // from DwmGetCompositionTimingInfo or measured intervals
    let render_est  = ewma(last_warp_pass_ms) + safety (0.5 ms);
    sleep_until(next_vblank - render_est);          // high-res waitable timer
    let frame   = pacer.pick_frame_for(next_vblank); // real or interpolated, by target time
    let input   = input.cum_at(now());               // freshest possible
    run_warp_pass(frame, input);
    present();
}
```
Heavy passes (flow, interp) are never inside this loop; they run on the GPU thread as soon as a source frame lands.

## Pacer
- Track the real source interval `S` (EWMA of capture timestamp deltas).
- For M output frames per source frame, target presentation offsets `k * S / M` after B's arrival.
- If the source is irregular (stutter), do not interpolate across a gap bigger than 2.5x `S`. Repeat B instead.
- If the GPU falls behind, drop generated frames first, never real ones.

## System tuning
- `timeBeginPeriod(1)` and a `CreateWaitableTimerExW(..., CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)` for sleeping.
- MMCSS: `AvSetMmThreadCharacteristicsW("Games")` on present, gpu and input threads.
- `SetThreadPriority(TIME_CRITICAL)` for input and present threads.
- `IDXGIDevice::SetGPUThreadPriority(7)` (needs admin; ignore failure).
- Keep the overlay window the only DWM-composited surface on its monitor: fullscreen flip model gets "independent flip" (DWM bypass). Check with PresentMon that `Presentation Mode` shows `Hardware: Independent Flip`.
- Disable WGC border and the yellow capture frame (step 02).

## Capture-side latency
- Frame pool buffer count 2.
- Release each WGC frame immediately after the GPU copy.
- Ask users to run the game with its own vsync off and in borderless windowed mode.
- Cap the game 3-5 fps under the rate the GPU can sustain so its render queue stays empty (this is what Reflex 1 does inside the engine). Provide a built-in limiter: sleep-based cap on the *capture consumption* does not help, so document the recommended in-game or RTSS cap in the UI.

## Measurement
- Log per frame: capture-to-present latency (ms), pass times, queue depth.
- Show frame-time graph in stats overlay (step 11).

## Acceptance criteria
- Frame-time graph of output is flat (stddev under 0.3 ms) with M=2 at 60 fps source on target hardware.
- PresentMon confirms independent flip.
- Capture-to-present latency (no frame gen) under 8 ms; with 2x frame gen under one source interval + 8 ms.
