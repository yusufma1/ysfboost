//! Offline frame-generation runner (`boost --offline <path>`).
//!
//! Feeds a PNG sequence (directory, sorted by name) or a single PNG through
//! the same Upscaler/Flow/FrameGen passes as the live path, writing the
//! interpolated sequence to `<input>/out/` (or `<stem>_out/`). Video decoding
//! is out of scope; extract lossless frames with ffmpeg first.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use boost_gfx::{util, Gfx, ShaderCache};
use boost_passes::flow::FlowPipeline;
use boost_passes::framegen::{FrameGen, GenMode};
use boost_passes::mask::StaticMask;
use boost_passes::upscale::Upscaler;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};

use crate::config::Config;

/// Read back a slice (or a single-slice texture) into an RGBA PNG.
///
/// The source textures (upscaler / frame-gen output) are RGBA8_UNORM, so the
/// staging texture must use the same format for CopyResource /
/// CopySubresourceRegion to succeed.
fn read_slice_png(
    gfx: &Gfx,
    tex: &ID3D11Texture2D,
    slice: Option<u32>,
    w: u32,
    h: u32,
    path: &Path,
) -> Result<()> {
    let staging = util::create_staging_texture(&gfx.device, w, h, DXGI_FORMAT_R8G8B8A8_UNORM)
        .context("staging")?;
    unsafe {
        match slice {
            Some(s) => {
                gfx.context
                    .CopySubresourceRegion(&staging, 0, 0, 0, 0, tex, s, None);
            }
            None => {
                gfx.context.CopyResource(&staging, tex);
            }
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gfx.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .context("Map readback")?;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let row = (w * 4) as usize;
        let stride = mapped.RowPitch as usize;
        let src = mapped.pData as *const u8;
        for y in 0..h as usize {
            std::ptr::copy_nonoverlapping(src.add(y * stride), rgba.as_mut_ptr().add(y * row), row);
        }
        gfx.context.Unmap(&staging, 0);
        let img = image::RgbaImage::from_raw(w, h, rgba).context("wrapping output image")?;
        img.save(path)
            .with_context(|| format!("saving {}", path.display()))?;
    }
    Ok(())
}

fn upload_frame(gfx: &Gfx, img: &image::RgbaImage) -> Result<ID3D11Texture2D> {
    let (w, h) = img.dimensions();
    let mut bgra = img.as_raw().clone();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: bgra.as_ptr() as *const _,
        SysMemPitch: w * 4,
        SysMemSlicePitch: 0,
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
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
            .CreateTexture2D(&desc, Some(&data), Some(&mut tex))
            .context("CreateTexture2D(offline frame)")?;
    }
    tex.context("null offline frame texture")
}

pub fn run(input: &Path, config: &Config, shader_root: &Path) -> Result<()> {
    let cfg = config.effective(None);
    let (paths, out_dir): (Vec<PathBuf>, PathBuf) = if input.is_dir() {
        let mut v: Vec<PathBuf> = std::fs::read_dir(input)
            .with_context(|| format!("reading {}", input.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("png"))
                    .unwrap_or(false)
            })
            .collect();
        v.sort();
        (v, input.join("out"))
    } else {
        let stem = input
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "frame".into());
        let dir = input
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!("{stem}_out"));
        (vec![input.to_path_buf()], dir)
    };
    if paths.is_empty() {
        bail!("no PNG frames found in {}", input.display());
    }
    std::fs::create_dir_all(&out_dir)?;

    let gfx = Gfx::create().context("creating D3D11 device")?;
    let mut cache = ShaderCache::new(shader_root)?;
    let first = image::open(&paths[0])
        .with_context(|| format!("decoding {}", paths[0].display()))?
        .to_rgba8();
    let (src_w, src_h) = first.dimensions();
    let (dst_w, dst_h) = (src_w * 2, src_h * 2);
    let (out_w, out_h) = (dst_w, dst_h);

    let upscaler = Upscaler::new(&gfx, &mut cache, dst_w, dst_h)?;
    let mut flow = FlowPipeline::new(&gfx, &mut cache, src_w, src_h)?;
    let framegen = FrameGen::new(&gfx, &mut cache, dst_w, dst_h)?;
    let mult = if paths.len() > 1 {
        cfg.multiplier.clamp(1, 8)
    } else {
        1
    };
    let sharpness = cfg.sharpness.clamp(0.0, 1.0);
    let mut mask = if mult > 1 {
        Some(StaticMask::new(&gfx, &mut cache, dst_w, dst_h)?)
    } else {
        None
    };

    let mut out_idx = 0u32;
    let write_upscaled = |gfx: &Gfx, slice: u32, idx: &mut u32| -> Result<()> {
        let path = out_dir.join(format!("frame_{:05}.png", *idx));
        read_slice_png(gfx, upscaler.output_tex(), Some(slice), out_w, out_h, &path)?;
        *idx += 1;
        Ok(())
    };

    let mut cur_slice = 0u32;
    let tex0 = upload_frame(&gfx, &first)?;
    let srv0 = util::create_srv(&gfx.device, &util::cast_resource(&tex0))?;
    flow.update_luma(&gfx, &srv0)?;
    upscaler.run(&gfx, &srv0, src_w, src_h, 0, sharpness)?;
    // First real frame (upscaled A).
    write_upscaled(&gfx, 0, &mut out_idx)?;
    if paths.len() == 1 {
        tracing::info!(frames = 1, out = %out_dir.display(), "offline upscale written");
        return Ok(());
    }

    for path in paths.iter().skip(1) {
        let img = image::open(path)
            .with_context(|| format!("decoding {}", path.display()))?
            .to_rgba8();
        let tex = upload_frame(&gfx, &img)?;
        let srv = util::create_srv(&gfx.device, &util::cast_resource(&tex))?;
        flow.update_luma(&gfx, &srv)?;
        flow.compute_flow(&gfx)?;
        let b = 1 - cur_slice;
        upscaler.run(&gfx, &srv, src_w, src_h, b, sharpness)?;
        if mult > 1 {
            let mask = mask.as_mut().context("static mask")?;
            mask.run(
                &gfx,
                upscaler.output_srv(),
                flow.flow_srv(),
                flow.flow_size_f32(),
                flow.flow_scale(),
                cur_slice,
                b,
            )?;
            framegen.generate(
                &gfx,
                GenMode::Interpolate,
                mult,
                upscaler.output_srv(),
                flow.flow_srv(),
                flow.conf_srv(),
                flow.prev_flow_srv(),
                mask.current_srv(),
                flow.flow_size_f32(),
                flow.flow_scale(),
                cur_slice,
                b,
            )?;
            let gen_tex = framegen.output_texture();
            for k in 0..(mult - 1) {
                let p = out_dir.join(format!("frame_{:05}.png", out_idx));
                read_slice_png(&gfx, gen_tex, Some(k), out_w, out_h, &p)?;
                out_idx += 1;
            }
        }
        write_upscaled(&gfx, b, &mut out_idx)?;
        cur_slice = b;
    }
    tracing::info!(frames = out_idx, out = %out_dir.display(), "offline interpolation written");
    Ok(())
}
