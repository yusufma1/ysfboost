//! Flow accuracy: feed two generated frames with a known horizontal shift and
//! assert the median flow matches (step 12). Skips cleanly on hosts without a
//! D3D11 device (e.g. cross-compile-only CI).

use boost_gfx::{util, Gfx, ShaderCache};
use boost_passes::flow::FlowPipeline;
use std::path::PathBuf;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16_SINT};

fn shader_root() -> PathBuf {
    std::env::var_os("BOOST_SHADERS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../../shaders"))
}

const W: u32 = 640;
const H: u32 = 360;

fn pattern(x: i32, y: i32) -> u8 {
    // Multi-scale texture: 16px blocks, diagonal stripes and finer cell noise
    // so every pyramid level except the coarsest has usable gradients.
    let bx = x.div_euclid(16);
    let by = y.div_euclid(16);
    let block = ((bx * 7 + by * 13) & 3) as f32 * 40.0;
    let stripes = ((x + y) as f32 * 0.35).sin() * 30.0 + (x as f32 * 0.13).cos() * 18.0;
    let fine = (((x * 5) ^ (y * 3)) & 7) as f32 * 6.0;
    (128.0 + block - 60.0 + stripes + fine).clamp(0.0, 255.0) as u8
}

fn upload(gfx: &Gfx, shift_x: i32, shift_y: i32) -> anyhow::Result<ID3D11ShaderResourceView> {
    let mut pixels = vec![0u8; (W * H * 4) as usize];
    for y in 0..H as i32 {
        for x in 0..W as i32 {
            let v = pattern(x - shift_x, y - shift_y);
            let i = ((y as u32 * W + x as u32) * 4) as usize;
            pixels[i] = v;
            pixels[i + 1] = v;
            pixels[i + 2] = v;
            pixels[i + 3] = 255;
        }
    }
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr() as *const _,
        SysMemPitch: W * 4,
        SysMemSlicePitch: 0,
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: W,
        Height: H,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex: Option<ID3D11Texture2D> = None;
    unsafe {
        gfx.device
            .CreateTexture2D(&desc, Some(&data), Some(&mut tex))?;
    }
    let tex = tex.ok_or_else(|| anyhow::anyhow!("null test texture"))?;
    let srv = util::create_srv(&gfx.device, &util::cast_resource(&tex))?;
    Ok(srv)
}

fn median_flow_px(flow: &FlowPipeline, gfx: &Gfx) -> anyhow::Result<(f32, f32)> {
    let (fw, fh) = flow.flow_dims();
    let bytes = util::readback_texture(
        &gfx.device,
        &gfx.context,
        flow.flow_texture(),
        fw,
        fh,
        DXGI_FORMAT_R16G16_SINT,
        fw * 4,
    )?;
    let mut xs: Vec<i16> = Vec::with_capacity((fw * fh) as usize);
    let mut ys: Vec<i16> = Vec::with_capacity((fw * fh) as usize);
    for px in bytes.as_chunks::<4>().0 {
        xs.push(i16::from_le_bytes([px[0], px[1]]));
        ys.push(i16::from_le_bytes([px[2], px[3]]));
    }
    xs.sort_unstable();
    ys.sort_unstable();
    let mid = xs.len() / 2;
    // Flow is stored in L1 (quarter-resolution) pixels; 1 unit = 4 source px.
    // Negated because the shader reports the offset from B back into A.
    let fx = -(xs[mid] as f32) * 4.0;
    let fy = -(ys[mid] as f32) * 4.0;
    Ok((fx, fy))
}

#[test]
fn flow_median_matches_known_shift_8px() {
    let gfx = match Gfx::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping flow accuracy test: D3D11 device unavailable: {e:?}");
            return;
        }
    };
    let mut cache = match ShaderCache::new(shader_root()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("skipping flow accuracy test: shader cache unavailable: {e:?}");
            return;
        }
    };
    let mut flow = FlowPipeline::new(&gfx, &mut cache, W, H).expect("flow pipeline");
    let a = upload(&gfx, 0, 0).expect("upload A");
    let b = upload(&gfx, 8, 0).expect("upload B");

    assert!(
        !flow.update_luma(&gfx, &a).expect("luma A"),
        "first frame has no previous"
    );
    assert!(flow.update_luma(&gfx, &b).expect("luma B"));
    flow.compute_flow(&gfx).expect("compute flow");
    let (fx, fy) = median_flow_px(&flow, &gfx).expect("readback flow");
    assert!(
        (fx - 8.0).abs() <= 0.3,
        "expected median flow +8 px, got {fx} px (y={fy})"
    );
    assert!(fy.abs() <= 0.3, "expected zero vertical flow, got {fy} px");
}

#[test]
fn flow_quantization_is_one_quarter_pixel_bucket() {
    // A 7 px shift lands on the nearest L1 bucket (8 px) because the final
    // flow grid stores integer quarter-resolution pixels. Documented limit.
    let gfx = match Gfx::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping flow quantization test: D3D11 device unavailable: {e:?}");
            return;
        }
    };
    let mut cache = match ShaderCache::new(shader_root()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("skipping flow quantization test: shader cache unavailable: {e:?}");
            return;
        }
    };
    let mut flow = FlowPipeline::new(&gfx, &mut cache, W, H).expect("flow pipeline");
    let a = upload(&gfx, 0, 0).expect("upload A");
    let b = upload(&gfx, 7, 0).expect("upload B");
    let _ = flow.update_luma(&gfx, &a).expect("luma A");
    let _ = flow.update_luma(&gfx, &b).expect("luma B");
    flow.compute_flow(&gfx).expect("compute flow");
    let (fx, fy) = median_flow_px(&flow, &gfx).expect("readback flow");
    assert!(
        (fx - 7.0).abs() <= 2.0,
        "expected ~7 px shift (bucket quantized), got {fx} px (y={fy})"
    );
}

#[test]
fn all_shader_passes_construct_on_gpu() {
    let gfx = match Gfx::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping shader compile test: D3D11 device unavailable: {e:?}");
            return;
        }
    };
    let mut cache = ShaderCache::new(shader_root()).expect("shader cache");
    let _upscaler = boost_passes::upscale::Upscaler::new(&gfx, &mut cache, 64, 36)
        .expect("upscaler shaders compile");
    let _flow = FlowPipeline::new(&gfx, &mut cache, 32, 18).expect("flow shaders compile");
    let _framegen = boost_passes::framegen::FrameGen::new(&gfx, &mut cache, 64, 36)
        .expect("framegen shaders compile");
    let _mask = boost_passes::mask::StaticMask::new(&gfx, &mut cache, 64, 36)
        .expect("static mask shader compiles");
    let _warp =
        boost_passes::warp::Warper::new(&gfx, &mut cache, 64, 36).expect("warp shader compiles");
    let _debug = boost_passes::debugview::DebugView::new(&gfx, &mut cache, 64, 36)
        .expect("debug view shader compiles");
    let _overlay =
        boost_passes::overlay::Overlay::new(&gfx, &mut cache).expect("overlay shaders compile");
    let _presenter =
        boost_passes::present::Presenter::new(&gfx, &mut cache).expect("present shaders compile");
}

#[test]
fn upscaler_runs_and_outputs_nonzero_slices() {
    use boost_passes::upscale::Upscaler;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

    let gfx = match Gfx::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping upscaler test: D3D11 device unavailable: {e:?}");
            return;
        }
    };
    let mut cache = ShaderCache::new(shader_root()).expect("shader cache");
    let upscaler = Upscaler::new(&gfx, &mut cache, 64, 36).expect("upscaler");
    let (sw, sh) = (32u32, 18u32);
    let mut pixels = vec![0u8; (sw * sh * 4) as usize];
    for y in 0..sh {
        for x in 0..sw {
            let i = ((y * sw + x) * 4) as usize;
            let on = ((x / 4 + y / 4) & 1) == 0;
            pixels[i] = if on { 200 } else { 40 };
            pixels[i + 1] = 120;
            pixels[i + 2] = if on { 30 } else { 220 };
            pixels[i + 3] = 255;
        }
    }
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr() as *const _,
        SysMemPitch: sw * 4,
        SysMemSlicePitch: 0,
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: sw,
        Height: sh,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut src_tex: Option<ID3D11Texture2D> = None;
    unsafe {
        gfx.device
            .CreateTexture2D(&desc, Some(&data), Some(&mut src_tex))
            .expect("source texture");
    }
    let src_tex = src_tex.expect("texture");
    let src_srv = util::create_srv(&gfx.device, &util::cast_resource(&src_tex)).expect("src srv");

    upscaler
        .run(&gfx, &src_srv, sw, sh, 0, 0.4)
        .expect("upscaler run slice 0");
    upscaler
        .run(&gfx, &src_srv, sw, sh, 1, 0.4)
        .expect("upscaler run slice 1");

    let staging = util::create_texture(
        &gfx.device,
        64,
        36,
        DXGI_FORMAT_R8G8B8A8_UNORM,
        2,
        1,
        D3D11_BIND_FLAG(0),
        D3D11_USAGE_STAGING,
        D3D11_CPU_ACCESS_READ,
    )
    .expect("staging");
    unsafe {
        gfx.context.CopyResource(&staging, upscaler.output_tex());
        for slice in 0..2u32 {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gfx.context
                .Map(&staging, slice, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map staging");
            let src = mapped.pData as *const u8;
            let mut nonzero = 0usize;
            let mut sum = 0usize;
            for y in 0..36usize {
                for x in 0..64usize {
                    let p = src.add(y * mapped.RowPitch as usize + x * 4);
                    let r = *p as usize;
                    let g = *p.add(1) as usize;
                    let b = *p.add(2) as usize;
                    if r + g + b > 0 {
                        nonzero += 1;
                    }
                    sum += r + g + b;
                }
            }
            gfx.context.Unmap(&staging, slice);
            assert!(
                nonzero > 64 * 36 * 9 / 10,
                "slice {slice} unexpectedly blank: {nonzero} nonzero pixels"
            );
            assert!(sum > 0);
        }
    }
}
