use anyhow::Result;
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::state::{bind_flags, div_up, set_uavs, unbind_compute};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugMode {
    Off,
    Flow,
    Confidence,
    StaticMask,
}

impl DebugMode {
    pub fn next(self) -> Self {
        match self {
            DebugMode::Off => DebugMode::Flow,
            DebugMode::Flow => DebugMode::Confidence,
            DebugMode::Confidence => DebugMode::StaticMask,
            DebugMode::StaticMask => DebugMode::Off,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DebugMode::Off => "off",
            DebugMode::Flow => "flow",
            DebugMode::Confidence => "confidence",
            DebugMode::StaticMask => "static mask",
        }
    }

    fn shader_mode(self) -> u32 {
        match self {
            DebugMode::Off => 0,
            DebugMode::Flow => 1,
            DebugMode::Confidence => 2,
            DebugMode::StaticMask => 3,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct DebugConstants {
    pub dst_size: [f32; 2],
    pub flow_size: [f32; 2],
    pub mode: u32,
    pub mag_scale: f32,
    pub pad: [f32; 2],
}

/// Debug visualisation pass (flow HSV / confidence / static mask) written to a
/// display-resolution texture that the presenter blits instead of the frame.
pub struct DebugView {
    cs: ID3D11ComputeShader,
    cb: ID3D11Buffer,
    output_tex: ID3D11Texture2D,
    output_srv: ID3D11ShaderResourceView,
    output_uav: ID3D11UnorderedAccessView,
    width: u32,
    height: u32,
}

impl DebugView {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache, width: u32, height: u32) -> Result<Self> {
        let device = &gfx.device;
        let cs = cache.create_compute(device, "debug_view.hlsl", "main")?;
        let cb =
            util::create_constant_buffer(device, std::mem::size_of::<DebugConstants>() as u32)?;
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
        mode: DebugMode,
        flow_srv: &ID3D11ShaderResourceView,
        conf_srv: &ID3D11ShaderResourceView,
        mask_srv: &ID3D11ShaderResourceView,
        flow_size: [f32; 2],
    ) -> Result<()> {
        if mode == DebugMode::Off {
            return Ok(());
        }
        let ctx = &gfx.context;
        let cb = DebugConstants {
            dst_size: [self.width as f32, self.height as f32],
            flow_size,
            mode: mode.shader_mode(),
            mag_scale: 0.25,
            pad: [0.0; 2],
        };
        unsafe {
            unbind_compute(ctx);
            util::write_constant_buffer(ctx, &self.cb, &cb)?;
            ctx.CSSetShader(&self.cs, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.CSSetShaderResources(
                0,
                Some(&[
                    Some(flow_srv.clone()),
                    Some(conf_srv.clone()),
                    Some(mask_srv.clone()),
                ]),
            );
            set_uavs(ctx, 0, &[Some(self.output_uav.clone())]);
            ctx.Dispatch(div_up(self.width, 8), div_up(self.height, 8), 1);
            unbind_compute(ctx);
        }
        Ok(())
    }
}

impl Drop for DebugView {
    fn drop(&mut self) {
        let _ = &self.output_tex;
    }
}
