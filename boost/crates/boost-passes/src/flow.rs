use anyhow::{anyhow, Result};
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::state::{bind_flags, div_up, set_uavs, unbind_compute};

const LUMA_LEVELS: usize = 4; // L0 half, L1 quarter, L2 eighth, L3 sixteenth
const FLOW_LEVELS: usize = 3; // block matching at L3, L2, L1

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct LumaConstants {
    pub dst_size: [u32; 2],
    pub src_size: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FlowConstants {
    pub dim: [u32; 2],
    pub out_dim: [u32; 2],
    pub coarse_dim: [u32; 2],
    pub has_coarse: u32,
    pub lambda: f32,
    pub pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FilterConstants {
    pub dim: [u32; 2],
    pub sad_scale: f32,
    pub pad: f32,
}

struct LumaLevel {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    uav: ID3D11UnorderedAccessView,
    w: u32,
    h: u32,
}

struct LumaSet {
    levels: Vec<LumaLevel>,
}

struct FlowLevel {
    flow_tex: ID3D11Texture2D,
    flow_srv: ID3D11ShaderResourceView,
    flow_uav: ID3D11UnorderedAccessView,
    _sad_tex: ID3D11Texture2D,
    sad_srv: ID3D11ShaderResourceView,
    sad_uav: ID3D11UnorderedAccessView,
    w: u32,
    h: u32,
    luma_w: u32,
    luma_h: u32,
}

struct FlowDir {
    levels: Vec<FlowLevel>,
}

fn make_luma_set(device: &ID3D11Device, dims: &[(u32, u32); LUMA_LEVELS]) -> Result<LumaSet> {
    let mut levels = Vec::with_capacity(LUMA_LEVELS);
    for &(w, h) in dims {
        let tex = util::create_default_tex(
            device,
            w,
            h,
            DXGI_FORMAT_R16_FLOAT,
            bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS),
        )?;
        let srv = util::create_srv(device, &util::cast_resource(&tex))?;
        let uav = util::create_uav(device, &util::cast_resource(&tex))?;
        levels.push(LumaLevel {
            tex,
            srv,
            uav,
            w,
            h,
        });
    }
    Ok(LumaSet { levels })
}

fn flow_grid(luma_w: u32, luma_h: u32) -> (u32, u32) {
    (div_up(luma_w, 8).max(1), div_up(luma_h, 8).max(1))
}

fn make_flow_dir(
    device: &ID3D11Device,
    luma_dims: &[(u32, u32); LUMA_LEVELS],
    final_grid: (u32, u32),
) -> Result<FlowDir> {
    let mut levels = Vec::with_capacity(FLOW_LEVELS);
    // j = 0 -> luma level 3 (1/16), j = 1 -> L2 (1/8), j = 2 -> L1 (1/4)
    for j in 0..FLOW_LEVELS {
        let lidx = 3 - j;
        let (lw, lh) = luma_dims[lidx];
        let (fw, fh) = if j == FLOW_LEVELS - 1 {
            final_grid
        } else {
            flow_grid(lw, lh)
        };
        let flow_tex = util::create_default_tex(
            device,
            fw,
            fh,
            DXGI_FORMAT_R16G16_SINT,
            bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS),
        )?;
        let flow_srv = util::create_srv(device, &util::cast_resource(&flow_tex))?;
        let flow_uav = util::create_uav(device, &util::cast_resource(&flow_tex))?;
        let sad_tex = util::create_default_tex(
            device,
            fw,
            fh,
            DXGI_FORMAT_R32_FLOAT,
            bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS),
        )?;
        let sad_srv = util::create_srv(device, &util::cast_resource(&sad_tex))?;
        let sad_uav = util::create_uav(device, &util::cast_resource(&sad_tex))?;
        levels.push(FlowLevel {
            flow_tex,
            flow_srv,
            flow_uav,
            _sad_tex: sad_tex,
            sad_srv,
            sad_uav,
            w: fw,
            h: fh,
            luma_w: lw,
            luma_h: lh,
        });
    }
    Ok(FlowDir { levels })
}

/// Optical flow pipeline: luma pyramid, coarse-to-fine block matching in both
/// directions, 3x3 median filter and confidence map.
pub struct FlowPipeline {
    cs_luma: ID3D11ComputeShader,
    cs_pyramid: ID3D11ComputeShader,
    cs_refine: ID3D11ComputeShader,
    cs_filter: ID3D11ComputeShader,
    pyramids: [LumaSet; 2],
    curr: usize,
    frames_seen: u64,
    flow_count: u64,
    forward: FlowDir,
    backward: FlowDir,
    final_flow: ID3D11Texture2D,
    final_flow_srv: ID3D11ShaderResourceView,
    final_flow_uav: ID3D11UnorderedAccessView,
    prev_flow: ID3D11Texture2D,
    prev_flow_srv: ID3D11ShaderResourceView,
    prev_flow_uav: ID3D11UnorderedAccessView,
    conf_tex: ID3D11Texture2D,
    conf_srv: ID3D11ShaderResourceView,
    conf_uav: ID3D11UnorderedAccessView,
    cb_luma: ID3D11Buffer,
    cb_refine: ID3D11Buffer,
    cb_filter: ID3D11Buffer,
    src_w: u32,
    src_h: u32,
    flow_w: u32,
    flow_h: u32,
    luma_dims: [(u32, u32); LUMA_LEVELS],
}

impl FlowPipeline {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache, src_w: u32, src_h: u32) -> Result<Self> {
        let device = &gfx.device;
        let src_w = src_w.max(16);
        let src_h = src_h.max(16);

        let cs_luma = cache.create_compute(device, "luma.hlsl", "main")?;
        let cs_pyramid = cache.create_compute(device, "pyramid.hlsl", "main")?;
        let cs_refine = cache.create_compute(device, "flow_refine.hlsl", "main")?;
        let cs_filter = cache.create_compute(device, "flow_filter.hlsl", "main")?;

        let mut luma_dims = [(0u32, 0u32); LUMA_LEVELS];
        let mut w = src_w;
        let mut h = src_h;
        for dim in luma_dims.iter_mut() {
            w = div_up(w, 2).max(1);
            h = div_up(h, 2).max(1);
            *dim = (w, h);
        }

        let pyramids = [
            make_luma_set(device, &luma_dims)?,
            make_luma_set(device, &luma_dims)?,
        ];

        let l1 = luma_dims[1]; // quarter resolution
        let final_grid = flow_grid(l1.0, l1.1);
        let forward = make_flow_dir(device, &luma_dims, final_grid)?;
        let backward = make_flow_dir(device, &luma_dims, final_grid)?;
        let (flow_w, flow_h) = final_grid;

        let bind = bind_flags(D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS);
        let final_flow =
            util::create_default_tex(device, flow_w, flow_h, DXGI_FORMAT_R16G16_SINT, bind)?;
        let final_flow_srv = util::create_srv(device, &util::cast_resource(&final_flow))?;
        let final_flow_uav = util::create_uav(device, &util::cast_resource(&final_flow))?;

        let prev_flow =
            util::create_default_tex(device, flow_w, flow_h, DXGI_FORMAT_R16G16_SINT, bind)?;
        let prev_flow_srv = util::create_srv(device, &util::cast_resource(&prev_flow))?;
        let prev_flow_uav = util::create_uav(device, &util::cast_resource(&prev_flow))?;

        let conf_tex =
            util::create_default_tex(device, flow_w, flow_h, DXGI_FORMAT_R8_UNORM, bind)?;
        let conf_srv = util::create_srv(device, &util::cast_resource(&conf_tex))?;
        let conf_uav = util::create_uav(device, &util::cast_resource(&conf_tex))?;

        let cb_luma =
            util::create_constant_buffer(device, std::mem::size_of::<LumaConstants>() as u32)?;
        let cb_refine =
            util::create_constant_buffer(device, std::mem::size_of::<FlowConstants>() as u32)?;
        let cb_filter =
            util::create_constant_buffer(device, std::mem::size_of::<FilterConstants>() as u32)?;

        let pipeline = Self {
            cs_luma,
            cs_pyramid,
            cs_refine,
            cs_filter,
            pyramids,
            curr: 1,
            frames_seen: 0,
            flow_count: 0,
            forward,
            backward,
            final_flow,
            final_flow_srv,
            final_flow_uav,
            prev_flow,
            prev_flow_srv,
            prev_flow_uav,
            conf_tex,
            conf_srv,
            conf_uav,
            cb_luma,
            cb_refine,
            cb_filter,
            src_w,
            src_h,
            flow_w,
            flow_h,
            luma_dims,
        };

        // prev_flow starts as zero so the extrapolation direction guard is neutral.
        unsafe {
            gfx.context
                .ClearUnorderedAccessViewUint(&pipeline.prev_flow_uav, &[0, 0, 0, 0]);
        }
        Ok(pipeline)
    }

    pub fn src_size(&self) -> (u32, u32) {
        (self.src_w, self.src_h)
    }

    pub fn flow_dims(&self) -> (u32, u32) {
        (self.flow_w, self.flow_h)
    }

    pub fn flow_size_f32(&self) -> [f32; 2] {
        [self.flow_w as f32, self.flow_h as f32]
    }

    /// Quarter-res pixel -> uv displacement. L1 pixels are 4 source pixels wide.
    pub fn flow_scale(&self) -> [f32; 2] {
        [4.0 / self.src_w as f32, 4.0 / self.src_h as f32]
    }

    pub fn flow_srv(&self) -> &ID3D11ShaderResourceView {
        &self.final_flow_srv
    }

    pub fn prev_flow_srv(&self) -> &ID3D11ShaderResourceView {
        &self.prev_flow_srv
    }

    pub fn conf_srv(&self) -> &ID3D11ShaderResourceView {
        &self.conf_srv
    }

    /// Final flow texture (RG16_SINT, quarter-res pixels) for debug readback.
    pub fn flow_texture(&self) -> &ID3D11Texture2D {
        &self.final_flow
    }

    /// Compute the luma pyramid for the newest captured frame and rotate the
    /// ping-pong sets. Returns true when a previous frame exists (flow valid).
    pub fn update_luma(
        &mut self,
        gfx: &Gfx,
        captured_srv: &ID3D11ShaderResourceView,
    ) -> Result<bool> {
        let ctx = &gfx.context;
        self.curr ^= 1;
        let set = &self.pyramids[self.curr];
        unsafe {
            unbind_compute(ctx);
            // L0 from captured colour.
            let l0 = &set.levels[0];
            let cb = LumaConstants {
                dst_size: [l0.w, l0.h],
                src_size: [self.src_w, self.src_h],
            };
            util::write_constant_buffer(ctx, &self.cb_luma, &cb)?;
            ctx.CSSetShader(&self.cs_luma, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb_luma.clone())]));
            ctx.CSSetShaderResources(0, Some(&[Some(captured_srv.clone())]));
            set_uavs(ctx, 0, &[Some(l0.uav.clone())]);
            ctx.Dispatch(div_up(l0.w, 8), div_up(l0.h, 8), 1);

            // L1..L3 via 2x2 box filter from the previous level.
            for i in 1..LUMA_LEVELS {
                unbind_compute(ctx);
                let prev = &set.levels[i - 1];
                let cur = &set.levels[i];
                let cb = LumaConstants {
                    dst_size: [cur.w, cur.h],
                    src_size: [prev.w, prev.h],
                };
                util::write_constant_buffer(ctx, &self.cb_luma, &cb)?;
                ctx.CSSetShader(&self.cs_pyramid, None);
                ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb_luma.clone())]));
                ctx.CSSetShaderResources(0, Some(&[Some(prev.srv.clone())]));
                set_uavs(ctx, 0, &[Some(cur.uav.clone())]);
                ctx.Dispatch(div_up(cur.w, 8), div_up(cur.h, 8), 1);
            }
            unbind_compute(ctx);
        }
        self.frames_seen += 1;
        Ok(self.frames_seen >= 2)
    }

    /// Must be called after `update_luma` returned true. Computes flow A->B,
    /// backward flow B->A, median filter and confidence.
    pub fn compute_flow(&mut self, gfx: &Gfx) -> Result<()> {
        let ctx = &gfx.context;
        unsafe {
            unbind_compute(ctx);
            if self.flow_count > 0 {
                // Preserve the previous pair's flow for the extrapolation guard.
                ctx.CopyResource(&self.prev_flow, &self.final_flow);
            }
        }

        let prev_idx = self.curr ^ 1;
        let curr_idx = self.curr;

        // Forward: A -> B, backward: B -> A.
        self.run_direction(ctx, prev_idx, curr_idx, false)?;
        self.run_direction(ctx, curr_idx, prev_idx, true)?;

        // Filter the final (L1) level.
        let fwd = &self.forward.levels[FLOW_LEVELS - 1];
        let bwd = &self.backward.levels[FLOW_LEVELS - 1];
        unsafe {
            unbind_compute(ctx);
            let cb = FilterConstants {
                dim: [self.flow_w, self.flow_h],
                sad_scale: 6.0,
                pad: 0.0,
            };
            util::write_constant_buffer(ctx, &self.cb_filter, &cb)?;
            ctx.CSSetShader(&self.cs_filter, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb_filter.clone())]));
            ctx.CSSetShaderResources(
                0,
                Some(&[
                    Some(fwd.flow_srv.clone()),
                    Some(bwd.flow_srv.clone()),
                    Some(fwd.sad_srv.clone()),
                ]),
            );
            set_uavs(
                ctx,
                0,
                &[
                    Some(self.final_flow_uav.clone()),
                    Some(self.conf_uav.clone()),
                ],
            );
            ctx.Dispatch(div_up(self.flow_w, 8), div_up(self.flow_h, 8), 1);
            unbind_compute(ctx);
        }
        self.flow_count += 1;
        Ok(())
    }

    fn run_direction(
        &self,
        ctx: &ID3D11DeviceContext,
        prev_idx: usize,
        curr_idx: usize,
        backward: bool,
    ) -> Result<()> {
        let prev_set = &self.pyramids[prev_idx];
        let curr_set = &self.pyramids[curr_idx];
        let dir = if backward {
            &self.backward
        } else {
            &self.forward
        };
        for j in 0..FLOW_LEVELS {
            let lvl = &dir.levels[j];
            let lidx = 3 - j;
            let coarse = if j > 0 {
                let c = &dir.levels[j - 1];
                Some((&c.flow_srv, [c.luma_w, c.luma_h]))
            } else {
                None
            };
            let (coarse_srv, coarse_dim, has_coarse) = match coarse {
                Some((srv, dims)) => (srv, dims, 1u32),
                None => (&self.final_flow_srv, [0u32, 0u32], 0u32),
            };
            // coarse texture grid dims (not luma dims): level j-1 flow grid
            let coarse_grid = if j > 0 {
                let c = &dir.levels[j - 1];
                [c.w, c.h]
            } else {
                [0, 0]
            };
            let _ = coarse_dim;
            unsafe {
                unbind_compute(ctx);
                let cb = FlowConstants {
                    dim: [lvl.luma_w, lvl.luma_h],
                    out_dim: [lvl.w, lvl.h],
                    coarse_dim: coarse_grid,
                    has_coarse,
                    lambda: 0.25,
                    pad: 0,
                };
                util::write_constant_buffer(ctx, &self.cb_refine, &cb)?;
                ctx.CSSetShader(&self.cs_refine, None);
                ctx.CSSetConstantBuffers(0, Some(&[Some(self.cb_refine.clone())]));
                ctx.CSSetShaderResources(
                    0,
                    Some(&[
                        Some(prev_set.levels[lidx].srv.clone()),
                        Some(curr_set.levels[lidx].srv.clone()),
                        Some(coarse_srv.clone()),
                    ]),
                );
                set_uavs(
                    ctx,
                    0,
                    &[Some(lvl.flow_uav.clone()), Some(lvl.sad_uav.clone())],
                );
                // One group per flow-grid cell (the shader maps gid.xy -> cell).
                ctx.Dispatch(lvl.w, lvl.h, 1);
            }
        }
        unbind_compute(ctx);
        Ok(())
    }
}

impl Drop for FlowPipeline {
    fn drop(&mut self) {
        let _ = &self.luma_dims;
        let _ = &self.conf_tex;
        let _ = &self.forward.levels[0].flow_tex;
        let _ = &self.backward.levels[0].flow_tex;
        let _ = &self.pyramids[0].levels[0].tex;
    }
}

#[allow(dead_code)]
fn _assert_pipeline_uses_context(_: &ID3D11DeviceContext) -> Result<()> {
    Err(anyhow!("unused"))
}
