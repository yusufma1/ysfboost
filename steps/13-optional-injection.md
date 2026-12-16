# Step 13 (optional): In-process hook for the lowest latency

## Why
Capture-based Boost adds about one frame of latency from WGC and can only see the final image. Running inside the game process removes the capture hop and lets Boost do the "Reflex 1" job properly: pace the game's own frames.

## What it gives you
- Hook `IDXGISwapChain::Present` (and `Present1`/`ResizeBuffers`): take the backbuffer directly, no capture.
- Cap/pace the game's frame rate from inside `Present` (sleep just before returning) to keep the render queue empty.
- Mark the moment of input sampling by hooking `GetRawInputData` / `GetCursorPos` / `XInputGetState` to know exactly which input a frame contains. This replaces the guessed `game_latency_ms` in step 07.
- If the game has D3D11 and you can find its depth buffer (heuristic: `D32_FLOAT`/`D24S8` texture, same size as backbuffer, cleared once per frame), you can add depth-aware warping and better disocclusion fill.

## Build
1. New crate `boost-hook` as a `cdylib`, plus `boost-injector` (CreateRemoteThread + LoadLibrary) for launching the game with the DLL.
2. Hook library: `retour` crate or MinHook via FFI. Find `Present` by creating a dummy swap chain and reading the vtable.
3. Share the same pass crates (`boost-passes`) so flow, interp and warp code is reused as-is.
4. Present path: Boost passes run on the game's device; output the final image into the game's backbuffer before calling the original `Present`.

## Safety
Anti-cheat systems (EAC, BattlEye, Vanguard, VAC on some titles) detect injected DLLs and hooks and can ban accounts. Only use this step in single-player games or titles without anti-cheat. Keep the capture-based path (steps 02-03) as the default for everything else.

## Acceptance criteria
- Works in at least two D3D11 test games without capture.
- Measured latency is lower than the capture path in the step 12 table.
