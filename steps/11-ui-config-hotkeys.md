# Step 11: Config, hotkeys, stats overlay

## config.toml
```toml
[general]
start_minimized = false
target_window_title = ""        # empty = use hotkey to pick foreground window

[upscale]
enabled = true
preset = "balanced"             # quality | balanced | performance | ultra
sharpness = 0.4                 # 0..1

[framegen]
multiplier = 2                  # 1 (off), 2, 3, 4
quality = "auto"                # auto | high | low
hud_protection = true

[latency]
late_warp = true
game_latency_ms = 25
px_per_count = 0.0              # 0 = auto-calibrate
hfov_deg = 0                    # 0 = use pure translation

[turbo]
enabled = false
latency_mode = "zero"           # zero | interpolate (see docs/03-turbo-zero.md)
use_hook = false
resolution_scale = 0.50
framegen_multiplier = 4
flow_resolution = "eighth"
auto_resize_game_window = true
auto_cap_to_refresh = true

[display]
vsync = false
tearing = true

[profiles."game.exe"]           # per-game overrides use same keys
upscale.preset = "performance"
```
Reload on file change. Per-game profiles are selected by process name of the captured window.

## Hotkeys (`RegisterHotKey`, global)
| Key | Action |
|---|---|
| Ctrl+Alt+B | Toggle Boost for foreground window |
| Ctrl+Alt+F | Cycle frame-gen multiplier |
| Ctrl+Alt+U | Cycle upscale preset |
| Ctrl+Alt+L | Toggle late warp |
| Ctrl+Alt+D | Cycle debug view (off, flow, confidence, static mask) |
| Ctrl+Alt+S | Toggle stats overlay |
| Ctrl+Alt+T | Toggle Turbo preset |

## Stats overlay
Draw with `egui` + a D3D11 backend, or a tiny bitmap font drawn by your own shader (fewer dependencies). Show:
- Real fps, output fps, capture-to-present latency
- Per-pass GPU ms (upscale, luma, flow, interp, warp, present)
- Frame-time graph (last 240 frames)
- Current quality level chosen by the governor, VRAM use
Excluded from capture like the main overlay.

## Tray
System tray icon: enable/disable, open config, quit.

## Acceptance criteria
- All hotkeys work while a game has focus.
- Editing config.toml changes behaviour live without restart.
- Stats overlay costs under 0.2 ms.
