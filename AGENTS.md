# Instructions for the coding agent

Project: Boost. Windows-only app written entirely in Rust (shaders in HLSL). Read README.md, docs/00-architecture.md and docs/01-latency-modes.md first. Lowest possible latency is the top requirement: never add a wait or a queue unless a step says so.

## Goal priority
1. Lowest latency. 2. Maximum displayed FPS (target 8-12x with the Turbo preset, see docs/02-max-performance.md). Turbo must also support the no-delay variant in docs/03-turbo-zero.md. 3. Image quality.

## Rules
- Rust stable, edition 2021. Crates: `windows` (windows-rs), `winit`, `anyhow`, `tracing`, `serde`, `toml`, `bytemuck`.
- Graphics API: Direct3D 11 (feature level 11_0 minimum) + HLSL compute shaders (cs_5_0). No wgpu, no Vulkan.
- Shaders live in `shaders/*.hlsl`, compiled at startup with `D3DCompile` (and cached to disk). Hot-reload in debug builds.
- No heap allocation and no texture creation in the per-frame path. Create everything at init/resize.
- Use `f32` in shaders. Do not rely on fp16 (Pascal GPUs run it very slowly).
- Wrap every GPU pass in a timestamp query and expose per-pass ms in the stats overlay.
- Work on ONE step at a time from `steps/`. Do not start the next step until acceptance criteria pass.
- After each step: `cargo fmt`, `cargo clippy -- -D warnings`, commit with message `step NN: <title>`.
- If something in a step is ambiguous, pick the simplest option that satisfies the acceptance criteria and note it in `NOTES.md`.
- Code snippets in the steps are sketches. Compile and test them, fix as needed.

## Workspace layout (create in step 01)
```
boost/
  Cargo.toml            (workspace)
  crates/
    boost-app/          (main.rs, config, hotkeys, UI)
    boost-capture/      (Windows Graphics Capture)
    boost-gfx/          (D3D11 device, swap chain, shader loader, pass timing)
    boost-passes/       (upscale, flow, interp, warp wrappers)
    boost-input/        (raw mouse input, QPC clock)
  shaders/
    upscale_easu.hlsl  upscale_rcas.hlsl
    luma.hlsl  pyramid.hlsl  flow_refine.hlsl  flow_filter.hlsl
    interp.hlsl  warp.hlsl  present.hlsl
  config.toml
```
