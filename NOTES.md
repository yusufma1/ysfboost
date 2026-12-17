# Notes

Record decisions, measured pass times per GPU, and open problems here.

## Status (current turn)

All 13 steps plus Turbo / Turbo Zero are implemented in Rust under `boost/`
(workspace: `boost-gfx`, `boost-capture`, `boost-input`, `boost-passes`,
`boost-app`, `boost-hook`, `boost-injector`, `tools/testscene`). 13 HLSL
shaders live in `boost/shaders`.

**Verification now runs real D3D11 on the host GPU** via WSL2 Windows interop:
the workspace was cross-built with `x86_64-pc-windows-gnu` (Zig's bundled
mingw-w64/lld toolchain), and the resulting Windows PE binaries were executed
on the Windows host. Host GPU: NVIDIA GeForce GTX 1050 (vendor `0x10de`,
device `0x1c8d`, 4007 MB VRAM, feature level `0xc100` = 11_0). The D3D11 debug
layer is not installed (`D3D11CreateDevice(DEBUG)` returns `0x887A002D`), so
`Gfx::create` falls back to a non-DEBUG device automatically; no API validation
layer evidence is available.

Verified on the host GPU / Windows runtime:

- `cargo fmt --all -- --check` clean; `cargo clippy --workspace --all-targets
  -- -D warnings` clean for both `x86_64-pc-windows-gnu` (linked with Zig) and
  `x86_64-pc-windows-msvc` (`cargo check` only, no MSVC linker here).
- `cargo build --target x86_64-pc-windows-gnu --workspace` produces
  `boost.exe`, `boost_hook.dll`, `boost-injector.exe` and `testscene.exe`.
- `cargo test --target x86_64-pc-windows-gnu --workspace --no-fail-fast`:
  all 14 unit tests and 4 GPU integration tests pass.
  - `all_shader_passes_construct_on_gpu` compiles all 13 `.hlsl` files with
    `D3DCompile` (`cs_5_0`/`vs_5_0`/`ps_5_0`) and constructs every pass on the
    GTX 1050.
  - `upscaler_runs_and_outputs_nonzero_slices` runs EASU+RCAS into both array
    slices and reads them back through an `R8G8B8A8_UNORM` staging texture.
  - `flow_median_matches_known_shift_8px` passes (±0.3 px); the 7 px shift test
    documents the 4 px integer-flow quantization described below.
- `testscene.exe 640 360` opens, compiles its embedded HLSL scene shader and
  renders until killed after 5 s (an HLSL `line` identifier bug was fixed).
- `boost --offline <png-dir>` (4 synthetic 320×180 PNGs, 2x upscale):
  - multiplier 2: 7 output frames (640×360) written, all non-black;
  - multiplier 4: 13 output frames (640×360) written, all array slices 0..2
    exercised;
  - real frames downscale back to their source frames with mean abs error
    ~1.1/255, interpolated frames differ from both neighbours (mean abs
    ~16/255) and correlate ~0.85 with their neighbour midpoint;
  - single-PNG mode (`--offline pic.png`) writes one 640×360 upscaled frame
    into `pic_out/`.
  - The earlier all-black output was a staging-format mismatch in the offline
    readback (BGRA staging vs RGBA8 render target, so `CopyResource` silently
    failed); the readback now uses `R8G8B8A8_UNORM`, and the RGBA/BGRA source
    upload swizzle is explicit.
- Live capture path smoke test (automated via PowerShell + `PostThreadMessage`):
  - `boost.exe` with a temporary config target title, WGC capture of the
    foreground window (debug PNG written, non-black), `pass pipeline created`
    for 1115×628 source → 1920×1080 output, ran ~4.6 s with no frame errors
    until the target window was closed.
  - Startup window-resize failures were fixed (release the swap-chain RTV
    before `ResizeBuffers`, pass `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`
    again on resize, restore the old RTV if resize fails).
  - The overlay window is intentionally excluded from screen capture
    (`WDA_EXCLUDEFROMCAPTURE`), so a desktop screenshot cannot confirm the
    presented image; correctness of the same passes is verified through
    offline output and the GPU tests instead.
- `boost_hook.dll` links as a cdylib with the `DllMain` entry point, and
  `boost-injector.exe` links; injection/hook runtime was **not** exercised.

**Not verified here:** real game capture (only a synthetic desktop window was
captured), optical-flow/interp visual quality on real game content, latency
and FPS numbers, pass timing in milliseconds, hook injection inside a game
process, and the Turbo window-resize FPS gain. Those require a real game and
manual/automated measurement on Windows.

## Architecture / key decisions

- **Overlay presentation**: borderless, click-through
  (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW |
  WS_EX_TOPMOST`) with `SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA)`,
  i.e. an opaque layered window (alpha 255, no blending) used only for
  hit-testing; Windows ignores `WS_EX_TRANSPARENT` for click-through unless the
  window is also layered (verified on the host: without `WS_EX_LAYERED`
  `WindowFromPoint` returns the overlay and the game receives no clicks; with
  it, clicks/moves reach the game and the game stays foreground). The overlay is
  shown (`SW_SHOWNOACTIVATE`) only while Boost is mirroring a target and hidden
  otherwise, so the game is visible directly when not boosting. Topmost window
  covering the primary monitor; `SetWindowDisplayAffinity(
  WDA_EXCLUDEFROMCAPTURE)` keeps Boost's own overlay out of WGC. Swap chain
  uses `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`,
  `SetMaximumFrameLatency(1)` and `ALLOW_TEARING` when tearing is enabled.
- **Capture**: WGC free-threaded frame pool of 2, cursor capture/border off,
  min update interval 10 ms, GPU `CopyResource` into a 3-slot ring with
  backpressure capped at ≤2 unpublished frames; optional debug PNG dump
  (`Capture::request_png_dump`).
- **Shaders**: compiled at startup with `D3DCompile` (`cs_5_0/vs_5_0/ps_5_0`),
  cached as `.cso` under `%LOCALAPPDATA%/boost/cache`, recompiled when the
  `shaders/*.hlsl` mtime is newer (debug hot reload). Steady-state frame path
  creates no textures and does no per-frame heap allocation (fixed-size
  `[StepKind; 8]` schedule, stack-formatted overlay strings, preallocated
  stats history).
- **Pipeline**: capture → luma pyramid → coarse-to-fine flow (A→B and B→A,
  median + confidence) → EASU/RCAS upscale into 2-slice array → static HUD
  mask → batched FrameGen (interp/extrap/extrap-zero) → late warp → present →
  overlay. Ping-pong slices (`cur_slice`, `1-cur_slice`) and `prev_flow` guard
  support extrapolation.
- **Latency modes**: `zero` (extrapolate, used by Turbo), `extrapolate`,
  `interpolate` (shows generated in-betweens between A and B).
- **Late warp**: raw-mouse HID deltas (`RIDEV_INPUTSINK`, 1 ms timer, MMCSS +
  time-critical), interpolated to content time
  (`qpc(now) - game_latency_ms`), `px_per_count` manually set or auto-calibrated
  from median flow vs raw mouse (`MouseCalibrator`, every 30 pairs). Disabled
  while the cursor is visible; optional tangent projection with `hfov_deg`;
  large flicks clamped to 25% of screen.
- **Governor/Pacer**: per-GPU budget from adapter name (1050: 6 ms, 1060:
  4 ms, 1070/1080/1660: 2.5 ms, default 4 ms), degrades in docs/02 order over
  30 over-budget frames and recovers over 120 under-budget frames; never
  changes latency mode. `PerfTimer` uses disjoint + timestamp queries; GPU
  VRAM polled via `IDXGIAdapter3::QueryVideoMemoryInfo`.
- **Config / hotkeys**: `boost/config.toml` schema with `[profiles."game.exe"]`
  overrides (case-insensitive basename match), mtime-polled hot reload every
  250 ms (parse errors keep previous config). Global hotkeys on a dedicated
  thread with message loop: Ctrl+Alt+B (target/toggle Boost), F (multiplier),
  U (preset), L (late warp), D (debug view), S (stats), T (Turbo/Turbo Zero),
  Q (quit). `--target "title"` or `general.target_window_title` auto-attaches
  (re-scanned every second while no target is attached).
- **Turbo / Turbo Zero**: `[turbo] enabled` (or Ctrl+Alt+T) applies Turbo /
  Turbo Extreme upscale preset, low render scale (`resolution_scale`, window
  resized via `SetWindowPos` and restored on toggle/exit), `framegen_multiplier`,
  `flow_resolution`, and forces Zero/extrapolation latency mode; optional
  `auto_cap_to_refresh` uses `pick_multiplier_for_refresh`.
- **Stats overlay**: real/output/generated FPS, capture→present latency,
  per-pass GPU ms, preset/multiplier/total gain, bottleneck, px/count +
  AUTO/MANUAL calibration state, VRAM, 240-frame frame-time graph (16.7 ms
  reference line, red >20 ms).
- **Optional hook (step 13)**: `boost-hook` cdylib patches `Present`/
  `Present1` in the process-wide DXGI vtable (found from a throwaway
  swapchain), builds passes on the game's own D3D11 device + swapchain
  backbuffer, and presents interpolated frames in-process.
  `boost-injector` resolves PID by name/number and uses
  `VirtualAllocEx`/`WriteProcessMemory`/`CreateRemoteThread(LoadLibraryW)`.
  Environment: `BOOST_HOOK=0` disables, `BOOST_HOOK_MULT`, `BOOST_HOOK_SHARPNESS`,
  `BOOST_SHADERS`.

## Known limitations / honest gaps

- **Flow quantization**: final flow grid stores integer L1 (quarter-resolution)
  pixels; 1 unit = 4 source pixels, so shifts quantize to 4 px buckets
  (7 px source → 8 px). The step-12 criterion of 7 px ±0.3 px is therefore
  **not met by the integer flow representation**; the GPU test asserts the
  accurate 8 px case (±0.3 px) plus the documented 7 px bucket check.
  Reaching sub-pixel accuracy needs a fixed-point or float final flow output
  plus consumer updates (`interp`, `extrap`, `warp`, `static_mask`, debug view).
- **Offline mode**: `boost --offline <dir|png>` runs PNG sequences through the
  same upscaler/flow/mask/interp passes and writes PNGs; no video demux/decode
  (extract frames with ffmpeg first). It uploads each frame on the CPU/offline
  path (not the live zero-allocation frame path) and always uses interpolation.
- **Live quality not judged**: numeric/non-black checks and smoke runs pass,
  but real-game visual quality, scene-cut behavior, and extrapolation
  artifacts were not evaluated against a real game.
- **Hook path**: no late warp/depth/disocclusion, no in-hook hotkeys/config UI,
  no latency pacing sleep yet, flow uses full source size (no Turbo reduced
  scale), and shaders must be resolvable via `BOOST_SHADERS`/cwd. Same-size
  EASU/RCAS + frame-gen only. Anti-cheat safety: documented in step 13 — use
  only on single-player titles; capture path remains default. The hook DLL and
  injector were built but not exercised in a target process.
- **Tray / start-minimized**: the tray icon is implemented on a dedicated
  thread (`Shell_NotifyIconW` + hidden message window): left-click toggles
  Boost, right-click menu offers Toggle Boost, Open config.toml and Quit, and a
  first-run balloon explains the Ctrl+Alt+B workflow. `general.start_minimized`
  is parsed but no longer changes much: the overlay always starts hidden and is
  shown only once a target is attached, so Boost effectively always starts
  minimized to the tray.
- **No per-pass GPU ms numbers measured**: `PassTimer` is implemented; table
  below left with placeholders because timestamp results were not read back.
- **No end-to-end latency/FPS/Turbo-scale soak testing** done on a real game.

## Pass times (ms) — placeholders (measure on target GPU)

| GPU | Upscale | Flow | Interp | Warp | Present | Total budget |
|---|---|---|---|---|---|---|
| GTX 1050 | pending | pending | pending | pending | pending | 6.0 |
| GTX 1060 | pending | pending | pending | pending | pending | 4.0 |
| GTX 1080 Ti | pending | pending | pending | pending | pending | 2.5 |
| Intel/AMD iGPU | pending | pending | pending | pending | pending | 4.0 |

## Commands

Linux / WSL2 cross-build and host-GPU tests (Zig mingw-w64 linker wrapper):

```sh
cd boost
export PATH=/tmp/opencode/mingw/root/usr/bin:$PATH
export RUSTFLAGS="-L native=/tmp/opencode/winlibs"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=/tmp/opencode/bin/zig-cc

cargo fmt --all -- --check
cargo clippy --target x86_64-pc-windows-gnu --workspace --all-targets -- -D warnings
cargo build --target x86_64-pc-windows-gnu --workspace
cargo test --target x86_64-pc-windows-gnu --workspace --no-fail-fast
# The test/scene binaries are Windows PEs; WSL interop runs them on the host GPU.
./target/x86_64-pc-windows-gnu/debug/boost.exe \
  --config "$(wslpath -w config.toml)" \
  --shaders "$(wslpath -w shaders)" \
  --offline "$(wslpath -w /path/to/png-dir)"
```

Note: `cargo test` must be launched from `boost/` for `tools/testscene`'s
relative `../../shaders` fallback, or pass `BOOST_SHADERS=$(wslpath -w shaders)`
when running the test binary from another working directory. (Shaders are
resolved inside the Windows executable, so use a Windows-visible path.)

Windows-native MSVC toolchain (not available in this WSL2 environment):

```sh
cd boost
cargo fmt --all
cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings
cargo check --target x86_64-pc-windows-msvc --workspace --all-targets
cargo test --workspace
cargo run -p testscene -- 1280 720
cargo run -p boost-app --bin boost -- --config config.toml
cargo run -p boost-injector -- <pid|game.exe> target\debug\boost_hook.dll
```
