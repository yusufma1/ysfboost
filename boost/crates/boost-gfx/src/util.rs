//! Minimal D3D11 helpers shared by all Boost crates.
//!
//! Rules from AGENTS.md: no heap allocation and no texture creation in the
//! per-frame path, so every helper here is meant to be called at init/resize.

use anyhow::{anyhow, Context, Result};
use windows::core::{Interface, PCSTR};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

#[allow(clippy::too_many_arguments)]
pub fn create_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    array_size: u32,
    mip_levels: u32,
    bind_flags: D3D11_BIND_FLAG,
    usage: D3D11_USAGE,
    cpu_access: D3D11_CPU_ACCESS_FLAG,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width.max(1),
        Height: height.max(1),
        MipLevels: mip_levels,
        ArraySize: array_size.max(1),
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind_flags.0 as u32,
        CPUAccessFlags: cpu_access.0 as u32,
        MiscFlags: 0,
    };
    let mut tex = None;
    unsafe {
        device
            .CreateTexture2D(&desc, None, Some(&mut tex))
            .context("ID3D11Device::CreateTexture2D")?;
    }
    tex.ok_or_else(|| anyhow!("CreateTexture2D returned a null texture"))
}

pub fn create_default_tex(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    bind_flags: D3D11_BIND_FLAG,
) -> Result<ID3D11Texture2D> {
    create_texture(
        device,
        width,
        height,
        format,
        1,
        1,
        bind_flags,
        D3D11_USAGE_DEFAULT,
        D3D11_CPU_ACCESS_FLAG(0),
    )
}

pub fn create_srv(
    device: &ID3D11Device,
    resource: &ID3D11Resource,
) -> Result<ID3D11ShaderResourceView> {
    let mut srv = None;
    unsafe {
        device
            .CreateShaderResourceView(resource, None, Some(&mut srv))
            .context("CreateShaderResourceView")?;
    }
    srv.ok_or_else(|| anyhow!("CreateShaderResourceView returned null"))
}

pub fn create_uav(
    device: &ID3D11Device,
    resource: &ID3D11Resource,
) -> Result<ID3D11UnorderedAccessView> {
    let mut uav = None;
    unsafe {
        device
            .CreateUnorderedAccessView(resource, None, Some(&mut uav))
            .context("CreateUnorderedAccessView")?;
    }
    uav.ok_or_else(|| anyhow!("CreateUnorderedAccessView returned null"))
}

pub fn create_rtv(
    device: &ID3D11Device,
    resource: &ID3D11Resource,
) -> Result<ID3D11RenderTargetView> {
    let mut rtv = None;
    unsafe {
        device
            .CreateRenderTargetView(resource, None, Some(&mut rtv))
            .context("CreateRenderTargetView")?;
    }
    rtv.ok_or_else(|| anyhow!("CreateRenderTargetView returned null"))
}

pub fn create_dsv(
    device: &ID3D11Device,
    resource: &ID3D11Resource,
) -> Result<ID3D11DepthStencilView> {
    let mut dsv = None;
    unsafe {
        device
            .CreateDepthStencilView(resource, None, Some(&mut dsv))
            .context("CreateDepthStencilView")?;
    }
    dsv.ok_or_else(|| anyhow!("CreateDepthStencilView returned null"))
}

pub fn create_sampler(
    device: &ID3D11Device,
    filter: D3D11_FILTER,
    address: D3D11_TEXTURE_ADDRESS_MODE,
) -> Result<ID3D11SamplerState> {
    let desc = D3D11_SAMPLER_DESC {
        Filter: filter,
        AddressU: address,
        AddressV: address,
        AddressW: address,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D11_COMPARISON_NEVER,
        BorderColor: [0.0; 4],
        MinLOD: 0.0,
        MaxLOD: f32::MAX,
    };
    let mut sampler = None;
    unsafe {
        device
            .CreateSamplerState(&desc, Some(&mut sampler))
            .context("CreateSamplerState")?;
    }
    sampler.ok_or_else(|| anyhow!("CreateSamplerState returned null"))
}

pub fn create_linear_clamp_sampler(device: &ID3D11Device) -> Result<ID3D11SamplerState> {
    create_sampler(
        device,
        D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        D3D11_TEXTURE_ADDRESS_CLAMP,
    )
}

pub fn create_constant_buffer(device: &ID3D11Device, size: u32) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: (size + 15) & !15,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut buf = None;
    unsafe {
        device
            .CreateBuffer(&desc, None, Some(&mut buf))
            .context("CreateBuffer(constant)")?;
    }
    buf.ok_or_else(|| anyhow!("CreateBuffer returned null"))
}

pub fn create_structured_buffer<T: bytemuck::Pod>(
    device: &ID3D11Device,
    count: u32,
    bind: D3D11_BIND_FLAG,
    dynamic: bool,
) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: count * std::mem::size_of::<T>() as u32,
        Usage: if dynamic {
            D3D11_USAGE_DYNAMIC
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: bind.0 as u32,
        CPUAccessFlags: if dynamic {
            D3D11_CPU_ACCESS_WRITE.0 as u32
        } else {
            0
        },
        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
        StructureByteStride: std::mem::size_of::<T>() as u32,
    };
    let mut buf = None;
    unsafe {
        device
            .CreateBuffer(&desc, None, Some(&mut buf))
            .context("CreateBuffer(structured)")?;
    }
    buf.ok_or_else(|| anyhow!("CreateBuffer returned null"))
}

pub fn write_constant_buffer<T: bytemuck::Pod>(
    context: &ID3D11DeviceContext,
    buffer: &ID3D11Buffer,
    data: &T,
) -> Result<()> {
    unsafe {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .context("Map(constant buffer)")?;
        std::ptr::copy_nonoverlapping(
            data as *const T as *const u8,
            mapped.pData as *mut u8,
            std::mem::size_of::<T>(),
        );
        context.Unmap(buffer, 0);
    }
    Ok(())
}

pub fn create_staging_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D11Texture2D> {
    create_texture(
        device,
        width,
        height,
        format,
        1,
        1,
        D3D11_BIND_FLAG(0),
        D3D11_USAGE_STAGING,
        D3D11_CPU_ACCESS_READ,
    )
}

/// Copy a GPU texture into a staging texture and return tightly packed rows of `row_bytes` each.
pub fn readback_texture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    source: &ID3D11Texture2D,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    row_bytes: u32,
) -> Result<Vec<u8>> {
    let staging = create_staging_texture(device, width, height, format)?;
    unsafe {
        context.CopyResource(&staging, source);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .context("Map(staging readback)")?;
        let mut out = vec![0u8; (row_bytes as usize) * (height as usize)];
        let src = mapped.pData as *const u8;
        let pitch = mapped.RowPitch as usize;
        for y in 0..height as usize {
            std::ptr::copy_nonoverlapping(
                src.add(y * pitch),
                out.as_mut_ptr().add(y * row_bytes as usize),
                row_bytes as usize,
            );
        }
        context.Unmap(&staging, 0);
        Ok(out)
    }
}

pub fn compile_shader_bytes(
    source: &[u8],
    entry: &str,
    target: &str,
    file_name: &str,
) -> Result<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D::Fxc::*;

    let entry_c = std::ffi::CString::new(entry)?;
    let target_c = std::ffi::CString::new(target)?;
    let name_c = std::ffi::CString::new(file_name)?;

    let mut code = None;
    let mut errors = None;
    let flags = D3DCOMPILE_OPTIMIZATION_LEVEL3
        | if cfg!(debug_assertions) {
            D3DCOMPILE_DEBUG | D3DCOMPILE_SKIP_OPTIMIZATION
        } else {
            0
        };
    unsafe {
        let res = D3DCompile(
            source.as_ptr() as *const core::ffi::c_void,
            source.len(),
            PCSTR(name_c.as_ptr() as *const u8),
            None,
            None,
            PCSTR(entry_c.as_ptr() as *const u8),
            PCSTR(target_c.as_ptr() as *const u8),
            flags,
            0,
            &mut code,
            Some(&mut errors),
        );
        if let Err(e) = res {
            let msg = errors
                .as_ref()
                .map(|blob| {
                    let ptr = blob.GetBufferPointer() as *const u8;
                    let len = blob.GetBufferSize();
                    String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
                })
                .unwrap_or_else(|| format!("{e:?}"));
            return Err(anyhow!(
                "HLSL compile failed for {file_name} [{entry}/{target}]: {msg}"
            ));
        }
        let blob = code.ok_or_else(|| anyhow!("D3DCompile returned no blob for {file_name}"))?;
        let ptr = blob.GetBufferPointer() as *const u8;
        let len = blob.GetBufferSize();
        Ok(std::slice::from_raw_parts(ptr, len).to_vec())
    }
}

pub fn cast_resource<T: Interface>(tex: &T) -> ID3D11Resource {
    tex.cast::<ID3D11Resource>()
        .expect("cast to ID3D11Resource")
}
