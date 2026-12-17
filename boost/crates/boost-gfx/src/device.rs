use anyhow::{anyhow, Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{WaitForSingleObjectEx, INFINITE};

use crate::util;

/// Device, immediate context and adapter info shared by every Boost pass.
pub struct Gfx {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub factory: IDXGIFactory6,
    pub adapter: IDXGIAdapter,
    pub adapter_name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_video_memory: usize,
    pub feature_level: D3D_FEATURE_LEVEL,
}

impl Gfx {
    /// Pick the high-performance adapter and create a D3D11 device (feature level 11_0 minimum).
    pub fn create() -> Result<Self> {
        let factory: IDXGIFactory6 = unsafe {
            CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))
                .context("CreateDXGIFactory2 (Windows 8.1+ required)")?
        };

        // Prefer the adapter that drives the display / is fastest. Older systems can fail
        // EnumAdapterByGpuPreference; fall back to adapter 0.
        let adapter = unsafe {
            factory
                .EnumAdapterByGpuPreference::<IDXGIAdapter>(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                .or_else(|_| factory.EnumAdapters(0))
                .context("no DXGI adapter found")?
        };
        let desc = unsafe {
            adapter
                .cast::<IDXGIAdapter1>()
                .and_then(|a1| a1.GetDesc1())
                .context("IDXGIAdapter1::GetDesc1")?
        };
        let adapter_name = String::from_utf16_lossy(
            &desc.Description[..desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len())],
        );

        let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT.0;
        if cfg!(debug_assertions) {
            flags |= D3D11_CREATE_DEVICE_DEBUG.0;
        }

        let feature_levels = [
            D3D_FEATURE_LEVEL_12_1,
            D3D_FEATURE_LEVEL_12_0,
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
        ];

        let try_create =
            |flags: u32| -> Result<(ID3D11Device, ID3D11DeviceContext, D3D_FEATURE_LEVEL)> {
                unsafe {
                    let mut device: Option<ID3D11Device> = None;
                    let mut context: Option<ID3D11DeviceContext> = None;
                    let mut level = D3D_FEATURE_LEVEL(0);
                    D3D11CreateDevice(
                        &adapter,
                        // With an explicit adapter DXGI requires UNKNOWN.
                        D3D_DRIVER_TYPE_UNKNOWN,
                        None,
                        D3D11_CREATE_DEVICE_FLAG(flags),
                        Some(&feature_levels),
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        Some(&mut level),
                        Some(&mut context),
                    )
                    .map_err(|e| anyhow!("D3D11CreateDevice: {e:?}"))?;
                    Ok((
                        device.ok_or_else(|| anyhow!("no D3D11 device"))?,
                        context.ok_or_else(|| anyhow!("no D3D11 context"))?,
                        level,
                    ))
                }
            };

        let (device, context, feature_level) = match try_create(flags) {
            Ok(v) => v,
            Err(first_err) if cfg!(debug_assertions) => {
                // The Graphics Tools optional feature may be missing; retry without DEBUG.
                tracing::warn!("debug D3D11 device failed ({first_err:?}); retrying without DEBUG");
                try_create(D3D11_CREATE_DEVICE_BGRA_SUPPORT.0)?
            }
            Err(e) => return Err(e),
        };

        tracing::info!(
            adapter = %adapter_name,
            vendor = format_args!("0x{:04x}", desc.VendorId),
            device_id = format_args!("0x{:04x}", desc.DeviceId),
            vram_mb = desc.DedicatedVideoMemory / (1024 * 1024),
            feature_level = format_args!("0x{:x}", feature_level.0),
            "D3D11 device ready"
        );

        Ok(Self {
            device,
            context,
            factory,
            adapter,
            adapter_name,
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            dedicated_video_memory: desc.DedicatedVideoMemory,
            feature_level,
        })
    }

    pub fn create_buffer(&self, desc: &D3D11_BUFFER_DESC) -> Result<ID3D11Buffer> {
        let mut buf = None;
        unsafe {
            self.device
                .CreateBuffer(desc, None, Some(&mut buf))
                .context("CreateBuffer")?;
        }
        buf.ok_or_else(|| anyhow!("CreateBuffer returned null"))
    }

    pub fn create_sampler(
        &self,
        filter: D3D11_FILTER,
        address: D3D11_TEXTURE_ADDRESS_MODE,
    ) -> Result<ID3D11SamplerState> {
        util::create_sampler(&self.device, filter, address)
    }
}

/// Flip-model overlay swap chain with waitable frame latency object.
pub struct SwapChain {
    pub swap: IDXGISwapChain1,
    pub waitable: HANDLE,
    pub hwnd: HWND,
    pub width: u32,
    pub height: u32,
    pub allow_tearing: bool,
    rtv: Option<ID3D11RenderTargetView>,
}

unsafe impl Send for SwapChain {}
unsafe impl Sync for SwapChain {}

impl SwapChain {
    pub fn new(
        gfx: &Gfx,
        hwnd: HWND,
        width: u32,
        height: u32,
        allow_tearing: bool,
    ) -> Result<Self> {
        let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0;
        if allow_tearing {
            flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0;
        }
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: BOOL(0),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: flags as u32,
        };
        let swap = unsafe {
            gfx.factory
                .CreateSwapChainForHwnd(&gfx.device, hwnd, &desc, None, None)
                .context("CreateSwapChainForHwnd")?
        };
        unsafe {
            let _ = gfx
                .factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let swap2: IDXGISwapChain2 = swap.cast().context("IDXGISwapChain2")?;
            swap2
                .SetMaximumFrameLatency(1)
                .context("SetMaximumFrameLatency(1)")?;
        }
        let swap2: IDXGISwapChain2 = swap.cast().context("IDXGISwapChain2")?;
        let waitable = unsafe { swap2.GetFrameLatencyWaitableObject() };
        if waitable.is_invalid() {
            return Err(anyhow!(
                "GetFrameLatencyWaitableObject returned an invalid handle"
            ));
        }
        let backbuffer: ID3D11Texture2D = unsafe { swap.GetBuffer(0)? };
        let rtv = util::create_rtv(&gfx.device, &util::cast_resource(&backbuffer))?;
        Ok(Self {
            swap,
            waitable,
            hwnd,
            width,
            height,
            allow_tearing,
            rtv: Some(rtv),
        })
    }

    fn create_backbuffer_rtv(&self, gfx: &Gfx) -> Result<ID3D11RenderTargetView> {
        let backbuffer: ID3D11Texture2D = unsafe { self.swap.GetBuffer(0)? };
        util::create_rtv(&gfx.device, &util::cast_resource(&backbuffer))
    }

    /// Current backbuffer render-target view.
    pub fn rtv(&self) -> &ID3D11RenderTargetView {
        self.rtv.as_ref().expect("swap chain has no render target")
    }

    pub fn resize(&mut self, gfx: &Gfx, width: u32, height: u32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return Ok(());
        }
        unsafe {
            gfx.context.OMSetRenderTargets(None, None);
            gfx.context.Flush();
        }
        // ResizeBuffers requires every reference to the backbuffer to be released.
        self.rtv = None;
        let resized = unsafe {
            let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
            if self.allow_tearing {
                flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING;
            }
            self.swap
                .ResizeBuffers(2, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, flags)
                .context("IDXGISwapChain1::ResizeBuffers")
        };
        if let Err(e) = resized {
            // The old backbuffer is still attached when ResizeBuffers fails.
            self.rtv = self.create_backbuffer_rtv(gfx).ok();
            return Err(e);
        }
        let rtv = self.create_backbuffer_rtv(gfx)?;
        self.width = width;
        self.height = height;
        self.rtv = Some(rtv);
        Ok(())
    }

    /// Block until the swap chain can accept another frame (max latency = 1).
    pub fn wait(&self) {
        unsafe {
            let _ = WaitForSingleObjectEx(self.waitable, INFINITE, BOOL(0));
        }
    }

    pub fn present(&self, vsync: bool) -> Result<()> {
        let (interval, flags) = if vsync {
            (1, DXGI_PRESENT(0))
        } else if self.allow_tearing {
            (0, DXGI_PRESENT_ALLOW_TEARING)
        } else {
            (0, DXGI_PRESENT(0))
        };
        unsafe {
            self.swap
                .Present(interval, flags)
                .ok()
                .context("IDXGISwapChain1::Present")?;
        }
        Ok(())
    }

    pub fn backbuffer(&self) -> Result<ID3D11Texture2D> {
        Ok(unsafe { self.swap.GetBuffer(0)? })
    }
}

impl Drop for SwapChain {
    fn drop(&mut self) {
        unsafe {
            if !self.waitable.is_invalid() {
                let _ = CloseHandle(self.waitable);
            }
        }
    }
}
