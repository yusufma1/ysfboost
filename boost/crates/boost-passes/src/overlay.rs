use anyhow::{anyhow, Context, Result};
use boost_gfx::{util, Gfx, ShaderCache};
use bytemuck::{Pod, Zeroable};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const ATLAS_W: usize = 128;
const ATLAS_H: usize = 64;
const CELL: usize = 8;
const COLS: usize = ATLAS_W / CELL;
const SOLID_CELL: usize = 96; // row 6, col 0 (ASCII 32..126 use cells 0..94)

const GLYPHS: &[(char, &str)] = &[
    (' ', "00000/00000/00000/00000/00000/00000/00000"),
    ('0', "01110/10001/10011/10101/11001/10001/01110"),
    ('1', "00100/01100/00100/00100/00100/00100/01110"),
    ('2', "01110/10001/00001/00010/00100/01000/11111"),
    ('3', "11110/00001/00001/01110/00001/00001/11110"),
    ('4', "00010/00110/01010/10010/11111/00010/00010"),
    ('5', "11111/10000/11110/00001/00001/10001/01110"),
    ('6', "00110/01000/10000/11110/10001/10001/01110"),
    ('7', "11111/00001/00010/00100/01000/01000/01000"),
    ('8', "01110/10001/10001/01110/10001/10001/01110"),
    ('9', "01110/10001/10001/01111/00001/00010/01100"),
    ('A', "01110/10001/10001/11111/10001/10001/10001"),
    ('B', "11110/10001/10001/11110/10001/10001/11110"),
    ('C', "01110/10001/10000/10000/10000/10001/01110"),
    ('D', "11100/10010/10001/10001/10001/10010/11100"),
    ('E', "11111/10000/10000/11110/10000/10000/11111"),
    ('F', "11111/10000/10000/11110/10000/10000/10000"),
    ('G', "01110/10001/10000/10111/10001/10001/01111"),
    ('H', "10001/10001/10001/11111/10001/10001/10001"),
    ('I', "01110/00100/00100/00100/00100/00100/01110"),
    ('J', "00111/00010/00010/00010/00010/10010/01100"),
    ('K', "10001/10010/10100/11000/10100/10010/10001"),
    ('L', "10000/10000/10000/10000/10000/10000/11111"),
    ('M', "10001/11011/10101/10101/10001/10001/10001"),
    ('N', "10001/11001/10101/10011/10001/10001/10001"),
    ('O', "01110/10001/10001/10001/10001/10001/01110"),
    ('P', "11110/10001/10001/11110/10000/10000/10000"),
    ('Q', "01110/10001/10001/10001/10101/10010/01101"),
    ('R', "11110/10001/10001/11110/10100/10010/10001"),
    ('S', "01111/10000/10000/01110/00001/00001/11110"),
    ('T', "11111/00100/00100/00100/00100/00100/00100"),
    ('U', "10001/10001/10001/10001/10001/10001/01110"),
    ('V', "10001/10001/10001/10001/10001/01010/00100"),
    ('W', "10001/10001/10001/10101/10101/10101/01010"),
    ('X', "10001/10001/01010/00100/01010/10001/10001"),
    ('Y', "10001/10001/01010/00100/00100/00100/00100"),
    ('Z', "11111/00001/00010/00100/01000/10000/11111"),
    ('.', "00000/00000/00000/00000/00000/00110/00110"),
    (':', "00000/00110/00110/00000/00110/00110/00000"),
    ('-', "00000/00000/00000/11111/00000/00000/00000"),
    ('+', "00000/00100/00100/11111/00100/00100/00000"),
    ('/', "00001/00001/00010/00100/01000/10000/10000"),
    ('%', "11001/11010/00010/00100/01000/01011/10011"),
    ('(', "00010/00100/01000/01000/01000/00100/00010"),
    (')', "01000/00100/00010/00010/00010/00100/01000"),
    ('>', "10000/01000/00100/00010/00100/01000/10000"),
    ('<', "00001/00010/00100/01000/00100/00010/00001"),
    ('=', "00000/00000/11111/00000/11111/00000/00000"),
    ('_', "00000/00000/00000/00000/00000/00000/11111"),
    (',', "00000/00000/00000/00000/00110/00110/00100"),
    ('!', "00100/00100/00100/00100/00100/00000/00100"),
    ('?', "01110/10001/00001/00010/00100/00000/00100"),
    ('#', "01010/01010/11111/01010/11111/01010/01010"),
    ('*', "00000/10101/01110/11111/01110/10101/00000"),
    ('~', "00000/00000/01000/10101/00010/00000/00000"),
];

fn glyph_for(c: char) -> Option<&'static str> {
    let uc = c.to_ascii_uppercase();
    GLYPHS.iter().find(|(ch, _)| *ch == uc).map(|(_, p)| *p)
}

fn build_atlas() -> Vec<u8> {
    let mut atlas = vec![0u8; ATLAS_W * ATLAS_H];
    for (c, pattern) in GLYPHS {
        let idx = (*c as usize).saturating_sub(32);
        if idx >= SOLID_CELL {
            continue;
        }
        let col = idx % COLS;
        let row = idx / COLS;
        for (y, row_str) in pattern.split('/').enumerate().take(7) {
            for (x, ch) in row_str.chars().enumerate().take(5) {
                if ch == '1' {
                    atlas[(row * CELL + y) * ATLAS_W + (col * CELL + x)] = 255;
                }
            }
        }
    }
    // Solid white cell for rectangles.
    let col = SOLID_CELL % COLS;
    let row = SOLID_CELL / COLS;
    for y in 0..CELL {
        for x in 0..CELL {
            atlas[(row * CELL + y) * ATLAS_W + (col * CELL + x)] = 255;
        }
    }
    atlas
}

fn glyph_uv(c: char) -> [f32; 4] {
    let found = glyph_for(c);
    let idx = if found.is_some() {
        (c.to_ascii_uppercase() as usize).saturating_sub(32)
    } else {
        ('?' as usize) - 32
    };
    let col = (idx % COLS) as f32;
    let row = (idx / COLS) as f32;
    let u0 = (col * CELL as f32) / ATLAS_W as f32;
    let v0 = (row * CELL as f32) / ATLAS_H as f32;
    let u1 = (col * CELL as f32 + 5.0) / ATLAS_W as f32;
    let v1 = (row * CELL as f32 + 7.0) / ATLAS_H as f32;
    [u0, v0, u1, v1]
}

fn solid_uv() -> [f32; 4] {
    let col = (SOLID_CELL % COLS) as f32;
    let row = (SOLID_CELL / COLS) as f32;
    let cx = (col * CELL as f32 + 4.0) / ATLAS_W as f32;
    let cy = (row * CELL as f32 + 4.0) / ATLAS_H as f32;
    [cx, cy, cx, cy]
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct OverlayVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct OverlayConstants {
    pub screen_size: [f32; 2],
    pub pad: [f32; 2],
}

const MAX_VERTS: usize = 32768;

/// Tiny bitmap-font stats overlay (own pixel shader, no egui dependency).
pub struct Overlay {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    cb: ID3D11Buffer,
    atlas_tex: ID3D11Texture2D,
    atlas_srv: ID3D11ShaderResourceView,
    sampler: ID3D11SamplerState,
    blend_state: ID3D11BlendState,
    vb: ID3D11Buffer,
    verts: Vec<OverlayVertex>,
    screen: [f32; 2],
}

impl Overlay {
    pub fn new(gfx: &Gfx, cache: &mut ShaderCache) -> Result<Self> {
        let device = &gfx.device;
        let (vs, vs_bytes) = cache.create_vertex_shader(device, "overlay.hlsl", "vs_main")?;
        let ps = cache.create_pixel_shader(device, "overlay.hlsl", "ps_main")?;
        let cb =
            util::create_constant_buffer(device, std::mem::size_of::<OverlayConstants>() as u32)?;

        let elements = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("POSITION"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 8,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("COLOR"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 16,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut input_layout = None;
        unsafe {
            device
                .CreateInputLayout(&elements, &vs_bytes, Some(&mut input_layout))
                .context("CreateInputLayout(overlay)")?;
        }
        let input_layout = input_layout.ok_or_else(|| anyhow!("null input layout"))?;

        // R8 atlas with initial data.
        let atlas = build_atlas();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: ATLAS_W as u32,
            Height: ATLAS_H as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: atlas.as_ptr() as *const core::ffi::c_void,
            SysMemPitch: ATLAS_W as u32,
            SysMemSlicePitch: 0,
        };
        let mut atlas_tex = None;
        unsafe {
            device
                .CreateTexture2D(&desc, Some(&init), Some(&mut atlas_tex))
                .context("CreateTexture2D(atlas)")?;
        }
        let atlas_tex = atlas_tex.ok_or_else(|| anyhow!("atlas texture null"))?;
        let atlas_srv = util::create_srv(device, &util::cast_resource(&atlas_tex))?;
        let sampler =
            gfx.create_sampler(D3D11_FILTER_MIN_MAG_MIP_POINT, D3D11_TEXTURE_ADDRESS_CLAMP)?;

        let blend_desc = D3D11_BLEND_DESC {
            AlphaToCoverageEnable: BOOL(0),
            IndependentBlendEnable: BOOL(0),
            RenderTarget: [D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: BOOL(1),
                SrcBlend: D3D11_BLEND_SRC_ALPHA,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            }; 8],
        };
        let mut blend_state = None;
        unsafe {
            device
                .CreateBlendState(&blend_desc, Some(&mut blend_state))
                .context("CreateBlendState")?;
        }
        let blend_state = blend_state.ok_or_else(|| anyhow!("blend state null"))?;

        let vb_desc = D3D11_BUFFER_DESC {
            ByteWidth: (MAX_VERTS * std::mem::size_of::<OverlayVertex>()) as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut vb = None;
        unsafe {
            device
                .CreateBuffer(&vb_desc, None, Some(&mut vb))
                .context("CreateBuffer(overlay vb)")?;
        }
        let vb = vb.ok_or_else(|| anyhow!("overlay vb null"))?;

        Ok(Self {
            vs,
            ps,
            input_layout,
            cb,
            atlas_tex,
            atlas_srv,
            sampler,
            blend_state,
            vb,
            verts: Vec::with_capacity(MAX_VERTS),
            screen: [1920.0, 1080.0],
        })
    }

    pub fn begin(&mut self, width: u32, height: u32) {
        self.verts.clear();
        self.screen = [width as f32, height as f32];
    }

    pub fn finish_begin(&mut self) -> Vec<OverlayVertex> {
        Vec::new()
    }

    pub fn text_width(text: &str, scale: f32) -> f32 {
        text.chars().count() as f32 * 6.0 * scale
    }

    fn push_quad(&mut self, x: f32, y: f32, w: f32, h: f32, uv: [f32; 4], color: [f32; 4]) {
        if self.verts.len() + 6 > MAX_VERTS {
            return;
        }
        let [u0, v0, u1, v1] = uv;
        let v = |px: f32, py: f32, u: f32, vv: f32| OverlayVertex {
            pos: [px, py],
            uv: [u, vv],
            color,
        };
        let a = v(x, y, u0, v0);
        let b = v(x + w, y, u1, v0);
        let c = v(x + w, y + h, u1, v1);
        let d = v(x, y + h, u0, v1);
        self.verts.extend_from_slice(&[a, b, c, a, c, d]);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        self.push_quad(x, y, w, h, solid_uv(), color);
    }

    pub fn text(&mut self, mut x: f32, y: f32, scale: f32, color: [f32; 4], text: &str) {
        for ch in text.chars() {
            if ch != ' ' {
                self.push_quad(x, y, 5.0 * scale, 7.0 * scale, glyph_uv(ch), color);
            }
            x += 6.0 * scale;
        }
    }

    pub fn draw(&mut self, gfx: &Gfx, rtv: &ID3D11RenderTargetView) -> Result<()> {
        if self.verts.is_empty() {
            return Ok(());
        }
        let ctx = &gfx.context;
        let cb = OverlayConstants {
            screen_size: self.screen,
            pad: [0.0; 2],
        };
        unsafe {
            util::write_constant_buffer(ctx, &self.cb, &cb)?;
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.screen[0],
                Height: self.screen[1],
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            let factor = [0.0f32; 4];
            ctx.OMSetBlendState(&self.blend_state, Some(&factor), 0xFFFF_FFFF);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&self.vb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .context("Map(overlay vb)")?;
            let bytes = self.verts.len() * std::mem::size_of::<OverlayVertex>();
            std::ptr::copy_nonoverlapping(
                self.verts.as_ptr() as *const u8,
                mapped.pData as *mut u8,
                bytes,
            );
            ctx.Unmap(&self.vb, 0);

            let stride = std::mem::size_of::<OverlayVertex>() as u32;
            let offset = 0u32;
            let vb_opt = Some(self.vb.clone());
            ctx.IASetVertexBuffers(
                0,
                1,
                Some(&vb_opt as *const Option<ID3D11Buffer>),
                Some(&stride as *const u32),
                Some(&offset as *const u32),
            );
            ctx.IASetInputLayout(&self.input_layout);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(self.atlas_srv.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.Draw(self.verts.len() as u32, 0);

            ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
            let null_srv: [Option<ID3D11ShaderResourceView>; 1] = [None];
            ctx.PSSetShaderResources(0, Some(&null_srv));
            ctx.IASetInputLayout(None);
        }
        let _ = &self.atlas_tex;
        Ok(())
    }
}
