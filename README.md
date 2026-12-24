# Boost: upscaler + frame generation + late-warp for any GPU (GTX 10xx and newer)

> **Status: beta.** This is an early preview build. Features are still changing,
> performance and image quality are not final, and some input/latency paths are
> still being tuned. Try it on a game you can restart and report issues.

A Rust + D3D11 tool that sits on top of any windowed/borderless game and:

| Feature | Inspired by | How we do it (no engine access needed) |
|---|---|---|
| Upscaling | DLSS Super Resolution | Edge-directional spatial upscaler (FSR1-style EASU + RCAS), optional tiny CNN |
| Frame generation | DLSS Frame Gen | Compute-shader optical flow + motion-compensated interpolation (2x to 4x) |
| Latency reduction | Reflex 2 Frame Warp | Raw mouse input, then reproject the last frame right before present |
| Pacing | Reflex 1 | Waitable swap chain, max latency 1, late-start scheduling |

Everything runs on plain compute shaders (D3D11, Shader Model 5), so a GTX 1050 works.
No Tensor Cores, no vendor SDKs.

## Max performance (10x goal)
Read `docs/02-max-performance.md`: Turbo preset stacks low render resolution (auto-resizes the game window) with 4x-8x frame generation, a governor to stay in budget, and a bottleneck detector.

## Turbo with no delay
Read `docs/03-turbo-zero.md`: Turbo multipliers + extrapolation + hook + late-warp on every frame, with camera motion taken from the real mouse input.

## Latency: how Boost avoids the delay Lossless Scaling has
Read `docs/01-latency-modes.md`. Short version: upscaling adds no delay, extrapolation frame gen adds no delay, an in-process hook removes the capture hop, and late-warp + pacing replace Reflex 2 / Reflex 1. Only interpolation mode adds a frame.

## Language
Rust for all application code (D3D11 via the `windows` crate); HLSL shaders loaded from Rust.

## How to use this folder with OpenCode
1. Open this folder in OpenCode.
2. Tell it: `Read AGENTS.md, docs/00-architecture.md and docs/01-latency-modes.md, then do steps/01 only. Stop when its acceptance criteria pass.`
3. Repeat for each step in order. Do not skip ahead. Every step ends with a runnable milestone.
4. Commit after each step.

## Roadmap
| Step | File | Milestone |
|---|---|---|
| 01 | steps/01-project-setup.md | Workspace builds, window opens |
| 02 | steps/02-capture.md | Game window captured into a GPU texture (zero copy) |
| 03 | steps/03-overlay-present.md | Click-through fullscreen overlay mirrors the game |
| 04 | steps/04-spatial-upscaler.md | Upscaling works (this alone gives +40-100% FPS) |
| 05 | steps/05-optical-flow.md | Flow field visualised correctly |
| 06 | steps/06-frame-generation.md | 2x then 3x/4x output frame rate |
| 07 | steps/07-late-warp.md | Mouse-driven reprojection (Reflex 2 style) |
| 08 | steps/08-pacing-latency.md | Stable pacing, measured latency |
| 09 | steps/09-gtx10-optimization.md | Fits frame budget on GTX 1050 |
| 10 | steps/10-temporal-and-ml.md | Optional quality boosters |
| 11 | steps/11-ui-config-hotkeys.md | Config, hotkeys, stats overlay |
| 12 | steps/12-testing-benchmarks.md | Ground-truth quality + latency tests |
| 13 | steps/13-optional-injection.md | In-process hook for lowest latency |
| Turbo | docs/02-max-performance.md | Implement after step 11: Turbo preset, 4x-8x frame gen |
| Turbo Zero | docs/03-turbo-zero.md | Implement after Turbo and step 13: no-delay Turbo |

## Targets (use these to judge each step)
- Upscale pass: under 1.5 ms at 1080p output on GTX 1060.
- Optical flow + interpolation: under 4 ms at 1080p on GTX 1060 (flow at 1/4 res).
- Late-warp pass: under 0.5 ms.
- Added input latency from frame gen: at most 1 source frame, partly hidden by late-warp.

## Naming / legal
Do not use the names "DLSS", "Reflex" or "Frame Warp" in the product. FSR1 code is MIT licensed:
keep the AMD copyright header if you port it.
