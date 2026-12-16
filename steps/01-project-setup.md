# Step 01: Project setup

## Goal
A Cargo workspace that builds and opens a window with a D3D11 device.

## Tasks
1. Create the workspace layout from AGENTS.md.
2. `boost-gfx`: create `ID3D11Device` + immediate context.
   - Flags: `D3D11_CREATE_DEVICE_BGRA_SUPPORT`, plus `DEBUG` in debug builds.
   - Feature levels: try 12_1, 12_0, 11_1, 11_0.
   - Pick the adapter that drives the display (enumerate with `IDXGIFactory6::EnumAdapterByGpuPreference(HIGH_PERFORMANCE)`).
3. Shader loader: `compile(path, entry, "cs_5_0")` using `D3DCompile`, cache bytecode in `%LOCALAPPDATA%/boost/cache`. In debug, watch file mtime and recompile.
4. Pass timer: wrap `D3D11_QUERY_TIMESTAMP` + `TIMESTAMP_DISJOINT` in a ring of 4 frames, read results 3 frames late so nothing stalls.
5. Logging with `tracing`.
6. `boost-app` opens a winit window, clears it to a color every frame through a swap chain.

## Cargo features for `windows` crate
`Win32_Graphics_Direct3D`, `Win32_Graphics_Direct3D11`, `Win32_Graphics_Direct3D_Fxc`, `Win32_Graphics_Dxgi`, `Win32_Graphics_Dxgi_Common`, `Win32_Foundation`, `Win32_UI_WindowsAndMessaging`, `Win32_UI_Input`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_System_Threading`, `Win32_Media`, `Graphics_Capture`, `Graphics_DirectX_Direct3D11`, `Win32_System_WinRT_Graphics_Capture`, `Win32_System_WinRT_Direct3D11`, `Foundation`.

## Acceptance criteria
- `cargo run` shows a window with a solid color.
- Log prints adapter name and feature level.
- Pass timer prints a (dummy) 0.0x ms for an empty compute dispatch.
