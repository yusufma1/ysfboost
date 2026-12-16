use anyhow::Result;
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::state::{bind_flags, div_up, set_uavs, unbind_compute};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct WarpConstants {
    pub dst_size: [f32; 2],
    pub shift_uv: [f32; 2],
    pub overscan: f32,
    pub mask_enabled: f32,
    pub slice: u32,
    pub pad: f32,
}

/// Late-warp pass: runs as late as possible before present on every output
/// frame (real or generated), shifting by the newest mouse input delta.
pub struct Warper {
    cs: ID3D11ComputeShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    output_tex: ID3D11Texture2D,
    output_srv: ID3D11ShaderResourceView,
    output_uav: ID3D11UnorderedAccessView,
    width: u32,
    height: u32,
}

impl Warper {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache, width: u32, height: u32) -> Result<Self> {
        let device = &gfx.device;
        let cs = cache.create_compute(device, "warp.hlsl", "main")?;
        let cb = util::create_constant_buffer(device, std::mem::size_of::<WarpConstants>() as u32)?;
        let sampler =
            gfx.create_sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_CLAMP)?;
        let output_tex = util::create_default_tex(
            device,
            width,
            height,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS),
        )?;
        let output_srv = util::create_srv(device, &util::cast_resource(&output_tex))?;
        let output_uav = util::create_uav(device, &util::cast_resource(&output_tex))?;
        Ok(Self {
            cs,
            cb,
            sampler,
            output_tex,
            output_srv,
            output_uav,
            width,
            height,
        })
    }

    pub fn output_srv(&self) -> &ID3D11ShaderResourceView {
        &self.output_srv
    }

    pub fn run(
        &self,
        gfx: &Gfx,
        src_array_srv: &ID3D11ShaderResourceView,
        mask_srv: &ID3D11ShaderResourceView,
        slice: u32,
        shift_uv: [f32; 2],
        mask_enabled: bool,
    ) -> Result<()> {
        let ctx = &gfx.context;
        let cb = WarpConstants {
            dst_size: [self.width as f32, self.height as f32],
            shift_uv,
            overscan: 1.01,
            mask_enabled: if mask_enabled { 1.0 } else { 0.0 },
            slice,
            pad: 0.0,
        };
        unsafe {
            unbind_compute(ctx);
            util::write_constant_buffer(ctx, &self.cb, &cb)?;
            ctx.CSSetShader(&self.cs, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.CSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.CSSetShaderResources(
                0,
                Some(&[Some(src_array_srv.clone()), Some(mask_srv.clone())]),
            );
            set_uavs(ctx, 0, &[Some(self.output_uav.clone())]);
            ctx.Dispatch(div_up(self.width, 8), div_up(self.height, 8), 1);
            unbind_compute(ctx);
        }
        Ok(())
    }
}

impl Drop for Warper {
    fn drop(&mut self) {
        let _ = &self.output_tex;
    }
}
