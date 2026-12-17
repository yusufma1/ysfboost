//! Synthetic D3D11 test scene (step 12): scrolling checkerboard, rotating
//! sprites, a fixed HUD and a mouse-driven camera. Everything is procedural in
//! one fullscreen pixel shader so the app is tiny and deterministic.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use boost_gfx::util;
use boost_gfx::{Gfx, ShaderCache, SwapChain};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::*;
use winit::dpi::PhysicalSize;
use winit::event::{Event, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowBuilder};

const SHADER: &str = r#"
cbuffer SceneCB : register(b0)
{
    float time;
    float pad;
    float2 cam;
    float2 res;
    float2 mouse;
};

struct VSOut
{
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

VSOut vs_main(uint vid : SV_VertexID)
{
    VSOut o;
    // Fullscreen triangle.
    float2 p = float2((vid << 1) & 2, vid & 2);
    o.pos = float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = p;
    return o;
}

float2 rot(float2 p, float a)
{
    float s = sin(a), c = cos(a);
    return float2(c * p.x - s * p.y, s * p.x + c * p.y);
}

float4 ps_main(VSOut i) : SV_Target
{
    float2 px = i.uv * res;
    float2 p = px + cam;

    // Scrolling checkerboard (camera + time scroll).
    float2 cell = floor((p + float2(time * 140.0, time * 60.0)) / 64.0);
    float chk = frac((cell.x + cell.y) * 0.5) * 2.0;
    float3 col = lerp(float3(0.08, 0.10, 0.16), float3(0.22, 0.28, 0.40), chk);
    // Fine grid lines.
    float2 g = abs(frac(p / 32.0) - 0.5);
    float grid = step(0.47, max(g.x, g.y));
    col = lerp(col, float3(0.45, 0.55, 0.75), grid * 0.35);

    // Four rotating sprites in world/camera space.
    for (int k = 0; k < 4; k++)
    {
        float fk = (float)k;
        float2 center = float2(260.0 + 360.0 * fk, 320.0 + 90.0 * sin(time * 0.7 + fk));
        float2 d = p - center;
        float ang = time * (0.8 + 0.35 * fk) * (k % 2 == 0 ? 1.0 : -1.0);
        float2 r = rot(d, ang);
        float inside = step(abs(r.x), 70.0) * step(abs(r.y), 46.0);
        float core = step(abs(r.x), 26.0) * step(abs(r.y), 16.0);
        float3 sc = (k % 2 == 0) ? float3(0.95, 0.35, 0.25) : float3(0.25, 0.85, 0.75);
        col = lerp(col, sc, inside * 0.95);
        col = lerp(col, float3(1.0, 0.95, 0.8), core);
    }

    // Fixed HUD (does not scroll with the camera): top bar, bottom bar and
    // corner blocks. This lets the static-mask pass find a stable region.
    if (px.y < 46.0 || px.y > res.y - 40.0)
    {
        col = lerp(col, float3(0.04, 0.05, 0.08), 0.92);
    }
    float hud_line = step(px.y, 4.0) + step(res.y - 4.0, px.y);
    col = lerp(col, float3(0.3, 0.9, 0.8), saturate(hud_line));
    float2 hp = float2(px.x, px.y);
    if (hp.x < 220.0 && hp.y < 46.0)
    {
        float bars = step(frac(hp.x / 24.0), 0.65) * step(frac(hp.y / 14.0), 0.55);
        col = lerp(col, float3(0.95, 0.85, 0.35), bars);
    }
    if (hp.x > res.x - 180.0 && hp.y > res.y - 70.0 && hp.y < res.y - 20.0)
    {
        float blocks = step(frac(hp.x / 28.0), 0.7) * step(frac(hp.y / 18.0), 0.6);
        col = lerp(col, float3(0.9, 0.4, 0.75), blocks);
    }

    // Software cursor crosshair at the mouse position.
    float2 md = abs(px - mouse);
    if ((md.x < 1.5 && md.y < 16.0) || (md.y < 1.5 && md.x < 16.0))
    {
        col = float3(1.0, 1.0, 1.0);
    }
    return float4(col, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SceneCb {
    time: f32,
    pad: f32,
    cam: [f32; 2],
    res: [f32; 2],
    mouse: [f32; 2],
}

fn hwnd_of(window: &Window) -> Result<HWND> {
    match window.window_handle()?.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as *mut c_void)),
        other => anyhow::bail!("unexpected window handle: {other:?}"),
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (width, height) = if args.len() >= 2 {
        (
            args[0].parse::<u32>().unwrap_or(1280),
            args[1].parse::<u32>().unwrap_or(720),
        )
    } else {
        (1280, 720)
    };

    let event_loop = EventLoop::new()?;
    let window = WindowBuilder::new()
        .with_title("Boost Test Scene")
        .with_inner_size(PhysicalSize::new(width, height))
        .build(&event_loop)?;
    let hwnd = hwnd_of(&window)?;

    let gfx = Gfx::create().context("creating D3D11 device")?;
    let _cache = ShaderCache::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders"))?;
    let mut swap = SwapChain::new(&gfx, hwnd, width, height, true)?;

    // Compile scene shaders directly (they are not one of the pass shaders).
    let vs_bytes =
        util::compile_shader_bytes(SHADER.as_bytes(), "vs_main", "vs_5_0", "testscene.hlsl")?;
    let ps_bytes =
        util::compile_shader_bytes(SHADER.as_bytes(), "ps_main", "ps_5_0", "testscene.hlsl")?;
    let device = &gfx.device;
    let mut vs_out: Option<ID3D11VertexShader> = None;
    let mut ps_out: Option<ID3D11PixelShader> = None;
    unsafe {
        device.CreateVertexShader(&vs_bytes, None, Some(&mut vs_out))?;
        device.CreatePixelShader(&ps_bytes, None, Some(&mut ps_out))?;
    }
    let vs = vs_out.context("null vertex shader")?;
    let ps = ps_out.context("null pixel shader")?;
    let cb_desc = D3D11_BUFFER_DESC {
        ByteWidth: std::mem::size_of::<SceneCb>() as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut cb_out: Option<ID3D11Buffer> = None;
    unsafe { device.CreateBuffer(&cb_desc, None, Some(&mut cb_out))? };
    let cb = cb_out.context("null scene cbuffer")?;
    let raster_desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        FrontCounterClockwise: false.into(),
        DepthClipEnable: true.into(),
        ..Default::default()
    };
    let mut raster_out: Option<ID3D11RasterizerState> = None;
    unsafe { device.CreateRasterizerState(&raster_desc, Some(&mut raster_out))? };
    let raster = raster_out.context("null rasterizer state")?;

    let start = Instant::now();
    let mut last_mouse: Option<(i32, i32)> = None;
    let mut cam = [0.0f32, 0.0f32];
    let mut mouse_screen = [width as f32 * 0.5, height as f32 * 0.5];

    event_loop.run(move |event, elwt| {
        elwt.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(1),
        ));
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => elwt.exit(),
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                if size.width >= 16 && size.height >= 16 {
                    let _ = swap.resize(&gfx, size.width, size.height);
                }
            }
            Event::AboutToWait => {
                // Mouse-driven camera: cursor position drives a pan offset.
                let mut pt = windows::Win32::Foundation::POINT::default();
                if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok()
                {
                    if let Some((lx, ly)) = last_mouse {
                        cam[0] += (pt.x - lx) as f32;
                        cam[1] += (pt.y - ly) as f32;
                    }
                    last_mouse = Some((pt.x, pt.y));
                }
                let mut origin = windows::Win32::Foundation::POINT::default();
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut origin);
                }
                if let Some((mx, my)) = last_mouse {
                    mouse_screen = [(mx - origin.x) as f32, (my - origin.y) as f32];
                }
                let time = start.elapsed().as_secs_f32();
                let cb_data = SceneCb {
                    time,
                    pad: 0.0,
                    cam,
                    res: [swap.width as f32, swap.height as f32],
                    mouse: mouse_screen,
                };
                unsafe {
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    if gfx
                        .context
                        .Map(&cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                        .is_ok()
                    {
                        std::ptr::copy_nonoverlapping(
                            &cb_data as *const SceneCb as *const u8,
                            mapped.pData as *mut u8,
                            std::mem::size_of::<SceneCb>(),
                        );
                        gfx.context.Unmap(&cb, 0);
                    }
                    let rtv = swap.rtv();
                    gfx.context
                        .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                    let vp = D3D11_VIEWPORT {
                        TopLeftX: 0.0,
                        TopLeftY: 0.0,
                        Width: swap.width as f32,
                        Height: swap.height as f32,
                        MinDepth: 0.0,
                        MaxDepth: 1.0,
                    };
                    gfx.context.RSSetViewports(Some(&[vp]));
                    gfx.context.RSSetState(&raster);
                    gfx.context.VSSetShader(&vs, None);
                    gfx.context.PSSetShader(&ps, None);
                    gfx.context
                        .VSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
                    gfx.context
                        .PSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
                    gfx.context.IASetPrimitiveTopology(winapi_topology());
                    gfx.context.Draw(3, 0);
                }
                // Periodically report scene timing when asked via env.
                if std::env::var_os("TESTSCENE_LOG").is_some() && (time as u32).is_multiple_of(5) {
                    tracing::info!(time, cam_x = cam[0], cam_y = cam[1], "testscene");
                }
                let _ = &gfx.context;
                if let Err(e) = swap.present(false) {
                    tracing::error!("present failed: {e:?}");
                }
            }
            _ => {}
        }
    })?;
    Ok(())
}

fn winapi_topology() -> windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY {
    windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST
}
