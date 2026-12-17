use anyhow::{Context, Result};
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::state::{bind_flags, div_up, set_uavs, unbind_compute};

/// Maximum frame-generation multiplier (Turbo supports up to 8x).
pub const MAX_MULTIPLIER: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenMode {
    Interpolate,
    Extrapolate,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct InterpConstants {
    pub dst_size: [f32; 2],
    pub flow_size: [f32; 2],
    pub flow_scale: [f32; 2],
    pub multiplier: u32,
    pub mode: u32,
    pub slice_a: u32,
    pub slice_b: u32,
    pub pad: [f32; 2],
}

/// Generates M-1 in-between frames into a display-resolution texture array in a
/// single compute dispatch per real frame pair.
pub struct FrameGen {
    cs_interp: ID3D11ComputeShader,
    cs_extrap: ID3D11ComputeShader,
    output_tex: ID3D11Texture2D,
    output_srv: ID3D11ShaderResourceView,
    output_uav: ID3D11UnorderedAccessView,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    width: u32,
    height: u32,
}

impl FrameGen {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache, width: u32, height: u32) -> Result<Self> {
        let device = &gfx.device;
        let cs_interp = cache.create_compute(device, "interp.hlsl", "main")?;
        let cs_extrap = cache.create_compute(device, "extrap.hlsl", "main")?;

        let output_tex = util::create_texture(
            device,
            width,
            height,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            MAX_MULTIPLIER - 1,
            1,
            bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS),
            D3D11_USAGE_DEFAULT,
            D3D11_CPU_ACCESS_FLAG(0),
        )
        .context("frame-gen output array")?;
        let output_srv = util::create_srv(device, &util::cast_resource(&output_tex))?;
        let output_uav = util::create_uav(device, &util::cast_resource(&output_tex))?;
        let cb =
            util::create_constant_buffer(device, std::mem::size_of::<InterpConstants>() as u32)?;
        let sampler =
            gfx.create_sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_CLAMP)?;

        Ok(Self {
            cs_interp,
            cs_extrap,
            output_tex,
            output_srv,
            output_uav,
            cb,
            sampler,
            width,
            height,
        })
    }

    pub fn width_height(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn output_srv(&self) -> &ID3D11ShaderResourceView {
        &self.output_srv
    }

    /// Output texture (array slices 0..max-1).
    pub fn output_texture(&self) -> &ID3D11Texture2D {
        &self.output_tex
    }

    /// Generate frames 1..M-1 for the pair in the upscaled 2-slice array.
    #[allow(clippy::too_many_arguments)]
    pub fn generate(
        &self,
        gfx: &Gfx,
        mode: GenMode,
        multiplier: u32,
        upscaled_srv: &ID3D11ShaderResourceView,
        flow_srv: &ID3D11ShaderResourceView,
        conf_srv: &ID3D11ShaderResourceView,
        prev_flow_srv: &ID3D11ShaderResourceView,
        mask_srv: &ID3D11ShaderResourceView,
        flow_size: [f32; 2],
        flow_scale: [f32; 2],
        slice_a: u32,
        slice_b: u32,
    ) -> Result<()> {
        let m = multiplier.clamp(1, MAX_MULTIPLIER);
        if m <= 1 {
            return Ok(());
        }
        let ctx = &gfx.context;
        let cb = InterpConstants {
            dst_size: [self.width as f32, self.height as f32],
            flow_size,
            flow_scale,
            multiplier: m,
            mode: match mode {
                GenMode::Interpolate => 0,
                GenMode::Extrapolate => 1,
            },
            slice_a,
            slice_b,
            pad: [0.0; 2],
        };
        let gx = div_up(self.width, 8);
        let gy = div_up(self.height, 8);
        unsafe {
            unbind_compute(ctx);
            util::write_constant_buffer(ctx, &self.cb, &cb)?;
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.CSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            match mode {
                GenMode::Interpolate => {
                    ctx.CSSetShader(&self.cs_interp, None);
                    ctx.CSSetShaderResources(
                        0,
                        Some(&[
                            Some(upscaled_srv.clone()),
                            Some(upscaled_srv.clone()),
                            Some(flow_srv.clone()),
                            Some(conf_srv.clone()),
                            Some(mask_srv.clone()),
                        ]),
                    );
                }
                GenMode::Extrapolate => {
                    ctx.CSSetShader(&self.cs_extrap, None);
                    ctx.CSSetShaderResources(
                        0,
                        Some(&[
                            Some(upscaled_srv.clone()),
                            Some(flow_srv.clone()),
                            Some(prev_flow_srv.clone()),
                            Some(conf_srv.clone()),
                            Some(mask_srv.clone()),
                        ]),
                    );
                }
            }
            set_uavs(ctx, 0, &[Some(self.output_uav.clone())]);
            ctx.Dispatch(gx, gy, m - 1);
            unbind_compute(ctx);
        }
        Ok(())
    }
}
