# Step 02: Capture the game window (zero copy)

## Goal
Get each game frame as an `ID3D11Texture2D` on the GPU, plus a high-precision timestamp.

## Approach: Windows Graphics Capture (WGC)
Works on Windows 10 1903+ for windowed/borderless games. Much lower overhead than screen scraping and gives textures directly.

## Tasks (`boost-capture`)
1. Pick target window: hotkey grabs `GetForegroundWindow()`. Store its HWND.
2. Create `GraphicsCaptureItem` via `IGraphicsCaptureItemInterop::CreateForWindow(hwnd)`.
3. Wrap the D3D11 device: `CreateDirect3D11DeviceFromDXGIDevice` to get `IDirect3DDevice`.
4. `Direct3D11CaptureFramePool::CreateFreeThreaded(device, B8G8R8A8UIntNormalized, 2, item.Size())`.
   - Buffer count 2 keeps latency low.
5. `session.SetIsBorderRequired(false)` (Win11), `session.SetIsCursorCaptureEnabled(false)` (draw our own cursor handling later), `session.SetMinUpdateInterval(1ms)` if available.
6. `FrameArrived` handler:
   - `frame.TryGetNextFrame()`, get `Surface()` then `IDirect3DDxgiInterfaceAccess::GetInterface::<ID3D11Texture2D>()`.
   - Read `frame.SystemRelativeTime()` (100 ns units, same clock as QPC base).
   - `CopyResource` into the next ring-buffer slot texture (GPU to GPU copy, cheap) and release the WGC frame immediately.
   - Also store `mouse_cumulative` from the input thread at this instant (see step 07).
7. Handle `ContentSize` change: recreate frame pool and ring textures.
8. Ring buffer of 3 slots: `{tex, srv, ts_qpc, mouse_cum, seq}`. Use an atomic index and drop the oldest if the consumer is slow (never block the capture callback).

## Acceptance criteria
- Debug mode saves a PNG of a captured frame (copy to staging, write with `image` crate).
- Capturing a 1080p game window costs under 3% extra GPU and adds no visible hitching.
- Log the measured capture rate and inter-frame jitter.
