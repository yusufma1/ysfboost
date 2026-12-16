use anyhow::Result;
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::state::{bind_flags, div_up, set_uavs, unbind_compute};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct MaskConstants {
    pub dst_size: [f32; 2],
    pub flow_size: [f32; 2],
    pub flow_scale: [f32; 2],
    pub luma_eps: f32,
    pub flow_eps: f32,
    pub slice_a: u32,
    pub slice_b: u32,
    pub pad: [f32; 2],
}

struct MaskTarget {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    uav: ID3D11UnorderedAccessView,
}

struct ZeroMask {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
}

/// Static HUD/UI detector with hysteresis (ping-pong R8 masks at display res).
pub struct StaticMask {
    cs: ID3D11ComputeShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    targets: [MaskTarget; 2],
    cur: usize,
    zero: ZeroMask,
    width: u32,
    height: u32,
}

impl StaticMask {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache, width: u32, height: u32) -> Result<Self> {
        let device = &gfx.device;
        let cs = cache.create_compute(device, "static_mask.hlsl", "main")?;
        let cb = util::create_constant_buffer(device, std::mem::size_of::<MaskConstants>() as u32)?;
        let sampler =
            gfx.create_sampler(D3D11_FILTER_MIN_MAG_MIP_POINT, D3D11_TEXTURE_ADDRESS_CLAMP)?;

        let make_target = || -> Result<MaskTarget> {
            let tex = util::create_default_tex(
                device,
                width,
                height,
                DXGI_FORMAT_R8_UNORM,
                bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS),
            )?;
            let srv = util::create_srv(device, &util::cast_resource(&tex))?;
            let uav = util::create_uav(device, &util::cast_resource(&tex))?;
            Ok(MaskTarget { tex, srv, uav })
        };

        let zero_tex = util::create_default_tex(
            device,
            1,
            1,
            DXGI_FORMAT_R8_UNORM,
            D3D11_BIND_SHADER_RESOURCE,
        )?;
        let zero_srv = util::create_srv(device, &util::cast_resource(&zero_tex))?;
        unsafe {
            let zero = [0u8; 1];
            gfx.context.UpdateSubresource(
                &util::cast_resource(&zero_tex),
                0,
                None,
                zero.as_ptr() as *const core::ffi::c_void,
                1,
                0,
            );
        }

        let target = make_target()?;
        let target2 = make_target()?;

        Ok(Self {
            cs,
            cb,
            sampler,
            targets: [target, target2],
            cur: 0,
            zero: ZeroMask {
                tex: zero_tex,
                srv: zero_srv,
            },
            width,
            height,
        })
    }

    pub fn reset(&mut self, gfx: &Gfx) {
        unsafe {
            unbind_compute(&gfx.context);
            for t in &self.targets {
                gfx.context
                    .ClearUnorderedAccessViewFloat(&t.uav, &[0.0, 0.0, 0.0, 0.0]);
            }
        }
        self.cur = 0;
    }

    /// Update the mask for the current pair. Returns the SRV of the newest mask.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        gfx: &Gfx,
        upscaled_srv: &ID3D11ShaderResourceView,
        flow_srv: &ID3D11ShaderResourceView,
        flow_size: [f32; 2],
        flow_scale: [f32; 2],
        slice_a: u32,
        slice_b: u32,
    ) -> Result<&ID3D11ShaderResourceView> {
        let ctx = &gfx.context;
        let prev = self.cur;
        let dst = 1 - self.cur;
        let cb = MaskConstants {
            dst_size: [self.width as f32, self.height as f32],
            flow_size,
            flow_scale,
            luma_eps: 0.02,
            flow_eps: 0.002,
            slice_a,
            slice_b,
            pad: [0.0; 2],
        };
        unsafe {
            unbind_compute(ctx);
            util::write_constant_buffer(ctx, &self.cb, &cb)?;
            ctx.CSSetShader(&self.cs, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.CSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.CSSetShaderResources(
                0,
                Some(&[
                    Some(upscaled_srv.clone()),
                    Some(upscaled_srv.clone()),
                    Some(flow_srv.clone()),
                    Some(self.targets[prev].srv.clone()),
                ]),
            );
            set_uavs(ctx, 0, &[Some(self.targets[dst].uav.clone())]);
            ctx.Dispatch(div_up(self.width, 8), div_up(self.height, 8), 1);
            unbind_compute(ctx);
        }
        self.cur = dst;
        Ok(&self.targets[self.cur].srv)
    }

    pub fn current_srv(&self) -> &ID3D11ShaderResourceView {
        &self.targets[self.cur].srv
    }

    /// 1x1 zero mask bound when HUD protection is disabled.
    pub fn zero_srv(&self) -> &ID3D11ShaderResourceView {
        &self.zero.srv
    }
}

impl Drop for StaticMask {
    fn drop(&mut self) {
        let _ = &self.zero.tex;
        let _ = &self.targets[0].tex;
    }
}
