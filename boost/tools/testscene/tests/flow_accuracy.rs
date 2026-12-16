//! Flow accuracy: feed two generated frames with a known horizontal shift and
//! assert the median flow matches (step 12). Skips cleanly on hosts without a
//! D3D11 device (e.g. cross-compile-only CI).

use boost_gfx::{util, Gfx, ShaderCache};
use boost_passes::flow::FlowPipeline;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16_SINT};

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
    let Ok(gfx) = Gfx::create() else {
        eprintln!("skipping flow accuracy test: D3D11 device unavailable");
        return;
    };
    let shader_root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders");
    let Ok(mut cache) = ShaderCache::new(shader_root) else {
        eprintln!("skipping flow accuracy test: shader cache unavailable");
        return;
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
    let Ok(gfx) = Gfx::create() else {
        eprintln!("skipping flow quantization test: D3D11 device unavailable");
        return;
    };
    let shader_root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders");
    let Ok(mut cache) = ShaderCache::new(shader_root) else {
        return;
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
