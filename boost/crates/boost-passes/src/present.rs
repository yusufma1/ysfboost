use anyhow::Result;
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct PresentConstants {
    pub dst_size: [f32; 2],
    pub src_size: [f32; 2],
    pub src_rect: [f32; 4],
    pub cursor_pos: [f32; 2],
    pub cursor_visible: f32,
    pub pad: f32,
}

/// Final fullscreen blit to the flip-model swap chain backbuffer.
pub struct Presenter {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
}

impl Presenter {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache) -> Result<Self> {
        let device = &gfx.device;
        let (vs, _bytes) = cache.create_vertex_shader(device, "present.hlsl", "vs_main")?;
        let ps = cache.create_pixel_shader(device, "present.hlsl", "ps_main")?;
        let cb =
            util::create_constant_buffer(device, std::mem::size_of::<PresentConstants>() as u32)?;
        let sampler =
            gfx.create_sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_CLAMP)?;
        Ok(Self {
            vs,
            ps,
            cb,
            sampler,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        gfx: &Gfx,
        src_srv: &ID3D11ShaderResourceView,
        rtv: &ID3D11RenderTargetView,
        dst_w: u32,
        dst_h: u32,
        src_w: u32,
        src_h: u32,
        src_rect: [f32; 4],
        cursor_pos: [f32; 2],
        cursor_visible: bool,
    ) -> Result<()> {
        let ctx = &gfx.context;
        let cb = PresentConstants {
            dst_size: [dst_w as f32, dst_h as f32],
            src_size: [src_w as f32, src_h as f32],
            src_rect,
            cursor_pos,
            cursor_visible: if cursor_visible { 1.0 } else { 0.0 },
            pad: 0.0,
        };
        unsafe {
            util::write_constant_buffer(ctx, &self.cb, &cb)?;
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: dst_w as f32,
                Height: dst_h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.IASetInputLayout(None);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(src_srv.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.Draw(3, 0);
        }
        Ok(())
    }
}
