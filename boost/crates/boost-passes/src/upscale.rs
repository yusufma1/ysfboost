use anyhow::{anyhow, Context, Result};
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::state::{bind_flags, div_up, set_uavs, unbind_compute};

/// Spatial upscale presets from steps/04-spatial-upscaler.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpscalePreset {
    Quality,
    Balanced,
    Performance,
    UltraPerf,
    Turbo,
    TurboExtreme,
}

impl UpscalePreset {
    pub fn scale(self) -> f32 {
        match self {
            UpscalePreset::Quality => 0.77,
            UpscalePreset::Balanced => 0.67,
            UpscalePreset::Performance => 0.58,
            UpscalePreset::UltraPerf => 0.50,
            UpscalePreset::Turbo => 0.40,
            UpscalePreset::TurboExtreme => 0.33,
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "quality" => UpscalePreset::Quality,
            "performance" => UpscalePreset::Performance,
            "ultra" | "ultraperf" | "ultra_perf" => UpscalePreset::UltraPerf,
            "turbo" => UpscalePreset::Turbo,
            "turbo_extreme" | "turboextreme" | "extreme" => UpscalePreset::TurboExtreme,
            _ => UpscalePreset::Balanced,
        }
    }

    pub fn next(self) -> Self {
        match self {
            UpscalePreset::Quality => UpscalePreset::Balanced,
            UpscalePreset::Balanced => UpscalePreset::Performance,
            UpscalePreset::Performance => UpscalePreset::UltraPerf,
            UpscalePreset::UltraPerf => UpscalePreset::Turbo,
            UpscalePreset::Turbo => UpscalePreset::TurboExtreme,
            UpscalePreset::TurboExtreme => UpscalePreset::Quality,
        }
    }

    pub fn lower(self) -> Self {
        let order = [
            UpscalePreset::Quality,
            UpscalePreset::Balanced,
            UpscalePreset::Performance,
            UpscalePreset::UltraPerf,
            UpscalePreset::Turbo,
            UpscalePreset::TurboExtreme,
        ];
        let idx = order.iter().position(|&p| p == self).unwrap_or(1);
        order[idx.saturating_sub(1)]
    }

    pub fn higher(self) -> Self {
        let order = [
            UpscalePreset::Quality,
            UpscalePreset::Balanced,
            UpscalePreset::Performance,
            UpscalePreset::UltraPerf,
            UpscalePreset::Turbo,
            UpscalePreset::TurboExtreme,
        ];
        let idx = order.iter().position(|&p| p == self).unwrap_or(1);
        order[(idx + 1).min(order.len() - 1)]
    }

    pub fn name(self) -> &'static str {
        match self {
            UpscalePreset::Quality => "quality",
            UpscalePreset::Balanced => "balanced",
            UpscalePreset::Performance => "performance",
            UpscalePreset::UltraPerf => "ultra",
            UpscalePreset::Turbo => "turbo",
            UpscalePreset::TurboExtreme => "turbo_extreme",
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct UpscaleConstants {
    pub src_size: [f32; 2],
    pub dst_size: [f32; 2],
    pub inv_scale: [f32; 2],
    pub sharpness: f32,
    pub slice: u32,
}

/// EASU + RCAS upscaler writing into a 2-slice display-resolution texture array
/// (the app ping-pongs the slices: one holds A, one holds the newest B).
pub struct Upscaler {
    pub width: u32,
    pub height: u32,
    cs_easu: ID3D11ComputeShader,
    cs_rcas: ID3D11ComputeShader,
    _intermediate_tex: ID3D11Texture2D,
    intermediate_srv: ID3D11ShaderResourceView,
    intermediate_uav: ID3D11UnorderedAccessView,
    output_tex: ID3D11Texture2D,
    output_srv: ID3D11ShaderResourceView,
    output_uav: ID3D11UnorderedAccessView,
    cb: ID3D11Buffer,
    _keep: Vec<ID3D11Texture2D>,
}

impl Upscaler {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache, width: u32, height: u32) -> Result<Self> {
        let device = &gfx.device;
        let cs_easu = cache.create_compute(device, "upscale_easu.hlsl", "main")?;
        let cs_rcas = cache.create_compute(device, "upscale_rcas.hlsl", "main")?;

        let bind = bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS);
        let intermediate_tex = util::create_texture(
            device,
            width,
            height,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            2,
            1,
            bind,
            D3D11_USAGE_DEFAULT,
            D3D11_CPU_ACCESS_FLAG(0),
        )
        .context("upscale intermediate array")?;
        let intermediate_srv = util::create_srv(device, &util::cast_resource(&intermediate_tex))?;
        let intermediate_uav = util::create_uav(device, &util::cast_resource(&intermediate_tex))?;

        let output_tex = util::create_texture(
            device,
            width,
            height,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            2,
            1,
            bind,
            D3D11_USAGE_DEFAULT,
            D3D11_CPU_ACCESS_FLAG(0),
        )
        .context("upscale output array")?;
        let output_srv = util::create_srv(device, &util::cast_resource(&output_tex))?;
        let output_uav = util::create_uav(device, &util::cast_resource(&output_tex))?;

        let cb =
            util::create_constant_buffer(device, std::mem::size_of::<UpscaleConstants>() as u32)?;
        Ok(Self {
            width,
            height,
            cs_easu,
            cs_rcas,
            _intermediate_tex: intermediate_tex,
            intermediate_srv,
            intermediate_uav,
            output_tex,
            output_srv,
            output_uav,
            cb,
            _keep: Vec::new(),
        })
    }

    /// Upscale `captured_srv` (game resolution) into display-resolution slice `slice`.
    pub fn run(
        &self,
        gfx: &Gfx,
        captured_srv: &ID3D11ShaderResourceView,
        src_w: u32,
        src_h: u32,
        slice: u32,
        sharpness: f32,
    ) -> Result<()> {
        let ctx = &gfx.context;
        let gx = div_up(self.width, 8);
        let gy = div_up(self.height, 8);
        unsafe {
            unbind_compute(ctx);

            // EASU: captured BGRA8 -> intermediate array slice
            let c = UpscaleConstants {
                src_size: [src_w as f32, src_h as f32],
                dst_size: [self.width as f32, self.height as f32],
                inv_scale: [
                    src_w as f32 / self.width.max(1) as f32,
                    src_h as f32 / self.height.max(1) as f32,
                ],
                sharpness,
                slice,
            };
            util::write_constant_buffer(ctx, &self.cb, &c)?;
            ctx.CSSetShader(&self.cs_easu, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.CSSetShaderResources(0, Some(&[Some(captured_srv.clone())]));
            set_uavs(ctx, 0, &[Some(self.intermediate_uav.clone())]);
            ctx.Dispatch(gx, gy, 1);

            // RCAS: intermediate array slice -> output array slice
            unbind_compute(ctx);
            let c2 = UpscaleConstants {
                src_size: [self.width as f32, self.height as f32],
                dst_size: [self.width as f32, self.height as f32],
                inv_scale: [1.0, 1.0],
                sharpness,
                slice,
            };
            util::write_constant_buffer(ctx, &self.cb, &c2)?;
            ctx.CSSetShader(&self.cs_rcas, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.CSSetShaderResources(0, Some(&[Some(self.intermediate_srv.clone())]));
            set_uavs(ctx, 0, &[Some(self.output_uav.clone())]);
            ctx.Dispatch(gx, gy, 1);

            unbind_compute(ctx);
        }
        Ok(())
    }

    pub fn output_srv(&self) -> &ID3D11ShaderResourceView {
        &self.output_srv
    }

    pub fn output_tex(&self) -> &ID3D11Texture2D {
        &self.output_tex
    }

    pub fn width_height(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl Upscaler {
    pub fn check_device_support(device: &ID3D11Device, format: DXGI_FORMAT) -> Result<()> {
        let mut support = D3D11_FEATURE_DATA_FORMAT_SUPPORT {
            InFormat: format,
            OutFormatSupport: 0,
        };
        unsafe {
            device
                .CheckFeatureSupport(
                    D3D11_FEATURE_FORMAT_SUPPORT,
                    &mut support as *mut _ as *mut core::ffi::c_void,
                    std::mem::size_of::<D3D11_FEATURE_DATA_FORMAT_SUPPORT>() as u32,
                )
                .map_err(|e| anyhow!("CheckFeatureSupport: {e:?}"))?;
        }
        Ok(())
    }
}
