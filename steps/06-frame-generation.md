# Step 06: Frame generation (interpolation)

## Goal
Produce M-1 new frames between each pair of real frames A and B, for 2x up to 8x output rate (Turbo, see docs/02-max-performance.md).

## Inputs
Upscaled A and B (display res), flow A to B (quarter res), confidence, optional static mask.

## For each in-between frame at time t = k/M (k = 1..M-1)
For output pixel `p` (uv coords) sample the flow bilinearly at `p` to get `F` (A to B displacement in uv):
```
colA = A.Sample(uv - t * F)
colB = B.Sample(uv + (1 - t) * F)
blend = lerp(colA, colB, t)               // motion compensated
safe  = lerp(A.Sample(uv), B.Sample(uv), t) // plain cross-fade
out   = lerp(safe, blend, conf)           // trust flow only where it is reliable
```
Pixels where `conf` is low (occlusions, fast unpredictable motion) degrade to a cross-fade, so artifacts become soft ghosting, not tearing.

## Extrapolation mode (no added delay)
Interpolation needs the future frame B before it can show anything. Extrapolation does not wait: when B arrives, show B immediately and generate the next on-screen frame from A and B only.
```
F   = flow A->B (per pixel)
out = B.Sample(uv - t * F)        // t = 0.5 for 2x, 1/3 and 2/3 for 3x: push B forward along its motion
```
- Use the backward-sampling form above so there are no holes; fill disocclusions at edges with the cross-fade/neighbour color.
- Reduce trust when motion changes direction: compare `F(A->B)` with the previous `F(prev->A)`; if they disagree, lower the extrapolation distance toward 0.
- Always run the late-warp pass (step 07) on the result.
- Config: `latency.mode = "extrapolate"`. Build interpolation first, then add this as a second shader (`extrap.hlsl`) sharing the same flow.

## Improvements (do in this order)
1. **Occlusion handling**: compute flow in both directions. If `A(uv - tF)` and `B(uv + (1-t)F)` differ a lot, one side is occluded. Pick the side whose backward flow agrees with F (forward-backward check).
2. **HUD / static UI protection**: build a static mask where `|A - B| < eps` AND flow is ~0 over a 5x5 neighbourhood for several frames. Copy static pixels from B directly (no warp), so health bars and crosshairs do not wobble.
3. **Flow upsampling that respects edges**: when sampling quarter-res flow at full res, use joint bilateral weights guided by the full-res luma, to stop motion leaking across object edges.
4. **Large motion clamp**: if `|F|` exceeds a threshold (scene cut, teleport), fall back to showing B.
5. **Scene-cut detector**: histogram difference of luma between A and B; on cut, skip interpolation for that pair.

## Output scheduling
Per source pair (A,B) with M=2: present interp(A,B,0.5), then B. With M=3: t=1/3, 2/3, then B. Hand frames to the present thread with their intended presentation offset (step 08).

## Acceptance criteria
- Visual: panning camera and a moving character show no tearing; HUD stays rock solid.
- Pass time per generated frame: under 1.2 ms at 1080p on GTX 1060 (interp only, flow is shared).
- Toggle hotkey switches 1x / 2x / 3x / 4x (up to 8x in Turbo) live.
- All in-between frames are produced in ONE batched dispatch into a texture array.
- Debug counter shows "generated fps" and "real fps".
