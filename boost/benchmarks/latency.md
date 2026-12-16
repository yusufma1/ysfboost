# Latency measurements (steps/12 §4)

Software capture-to-present latency is logged live by Boost's stats overlay
(`CAPTURE->PRESENT ... MS`) and is the only latency number available without
Windows hardware. End-to-end click-to-photon measurements require a Windows
GPU host + 240 fps camera / LDAT and are **not yet recorded**.

| Configuration | Mean (ms) | p95 (ms) | Method |
|---|---|---|---|
| Boost off | pending | pending | phone camera 240 fps / LDAT |
| Upscale only | pending | pending | pending |
| + frame gen | pending | pending | pending |
| + late warp | pending | pending | pending |

## Calibrating `game_latency_ms`
Run `tools/testscene` (mouse pans checkerboard), start with
`latency.game_latency_ms = 25`, vary until panning/stopping shows no overshoot
or lag, then record the value per game in `[profiles."game.exe"]`.
