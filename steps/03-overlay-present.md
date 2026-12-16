# Step 03: Overlay window and passthrough present

## Goal
A fullscreen overlay that shows the captured game, scaled with bilinear filtering, while the game still receives mouse/keyboard.

## Tasks
1. Create a borderless window covering the monitor the game is on:
   - styles: `WS_POPUP`; ex-styles: `WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`.
   - Do NOT use `WS_EX_LAYERED` alpha tricks; a normal opaque flip-model swap chain is faster.
2. Swap chain (`IDXGIFactory2::CreateSwapChainForHwnd`):
   - `DXGI_SWAP_EFFECT_FLIP_DISCARD`, 2 buffers, `B8G8R8A8_UNORM` (or R10G10B10A2 if HDR later).
   - Flags: `FRAME_LATENCY_WAITABLE_OBJECT | ALLOW_TEARING`.
   - `SetMaximumFrameLatency(1)`.
3. Present with `Present(0, DXGI_PRESENT_ALLOW_TEARING)` for uncapped / VRR, or `Present(1, 0)` for vsync (config option).
4. Fullscreen triangle vertex shader + pixel shader sampling the latest ring-buffer texture with a linear sampler.
5. Cursor: if the game hides the cursor (3D mode) draw nothing. If `GetCursorInfo` says showing, draw a small cursor sprite at the real position scaled by the same factor as the picture so it stays aligned.
6. Hotkey (default `Ctrl+Alt+B`) toggles the overlay.
7. Make sure the overlay is excluded from capture so we never capture ourselves: `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`.

## Acceptance criteria
- Game at 1280x720 windowed looks fullscreen (bilinear) on a 1920x1080 display.
- Mouse and keys still control the game.
- No flicker, no capture feedback loop, overlay present loop holds display refresh.
