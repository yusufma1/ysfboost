use windows::Win32::Graphics::Direct3D11::*;

/// Unbind every compute-stage resource. Called around passes so a resource is
/// never simultaneously bound as SRV and UAV (debug-layer clean, and required
/// before CopyResource/Clear calls in D3D11).
pub fn unbind_compute(context: &ID3D11DeviceContext) {
    unsafe {
        let null_srv: [Option<ID3D11ShaderResourceView>; 8] = Default::default();
        context.CSSetShaderResources(0, Some(&null_srv));
        let null_uav: [Option<ID3D11UnorderedAccessView>; 4] = Default::default();
        context.CSSetUnorderedAccessViews(0, 0, Some(null_uav.as_ptr()), None);
        context.CSSetShader(None, None);
        context.CSSetSamplers(0, Some(&[None, None]));
    }
}

pub fn unbind_pixel(context: &ID3D11DeviceContext) {
    unsafe {
        let null_srv: [Option<ID3D11ShaderResourceView>; 4] = Default::default();
        context.PSSetShaderResources(0, Some(&null_srv));
        context.OMSetRenderTargets(None, None);
    }
}

/// Bind compute UAVs starting at slot 0 (D3D11 expects a raw array pointer).
///
/// # Safety
/// `context` must be a valid immediate/device context and every entry in
/// `uavs` must stay alive for the duration of the bind.
pub unsafe fn set_uavs(
    context: &ID3D11DeviceContext,
    start: u32,
    uavs: &[Option<ID3D11UnorderedAccessView>],
) {
    context.CSSetUnorderedAccessViews(start, uavs.len() as u32, Some(uavs.as_ptr()), None);
}

pub fn bind_flags(a: D3D11_BIND_FLAG, b: D3D11_BIND_FLAG) -> D3D11_BIND_FLAG {
    D3D11_BIND_FLAG(a.0 | b.0)
}

pub fn div_up(a: u32, b: u32) -> u32 {
    a.div_ceil(b.max(1))
}
