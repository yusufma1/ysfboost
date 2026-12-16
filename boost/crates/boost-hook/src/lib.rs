//! Optional in-process D3D11 hook (step 13).
//!
//! Injects into a game, patches `IDXGISwapChain::Present` / `Present1` in the
//! shared DXGI vtable, and runs Boost's Upscaler + Flow + FrameGen directly on
//! the game's device before the real Present. The capture-based path remains
//! the default; use this only on single-player titles without anti-cheat.
//!
//! Environment variables:
//! - `BOOST_HOOK=0` disables processing (hook stays installed as pass-through)
//! - `BOOST_HOOK_MULT=1..8` frame-gen multiplier (default 2)
//! - `BOOST_HOOK_SHARPNESS=0..1` RCAS sharpness (default 0.4)

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::Mutex;

use boost_gfx::{util, Gfx};
use boost_passes::flow::FlowPipeline;
use boost_passes::framegen::{FrameGen, GenMode};
use boost_passes::mask::StaticMask;
use boost_passes::upscale::Upscaler;
use windows::core::{Interface, HRESULT};
use windows::Win32::Foundation::{BOOL, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory6, IDXGISwapChain, DXGI_PRESENT_PARAMETERS, DXGI_SWAP_CHAIN_DESC,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::Memory::{VirtualProtect, PAGE_EXECUTE_READWRITE};
use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

const PRESENT_SLOT: usize = 8;
const PRESENT1_SLOT: usize = 22;

static ORIG_PRESENT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static ORIG_PRESENT1: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static INSTALLED: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(true);
static CTX: Mutex<Option<HookCtx>> = Mutex::new(None);

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type Present1Fn =
    unsafe extern "system" fn(*mut c_void, u32, u32, *const DXGI_PRESENT_PARAMETERS) -> HRESULT;

enum FrameSource {
    Real,
    Generated(u32),
}

struct HookCtx {
    gfx: Gfx,
    width: u32,
    height: u32,
    copy_tex: ID3D11Texture2D,
    copy_srv: ID3D11ShaderResourceView,
    upscaler: Upscaler,
    flow: FlowPipeline,
    framegen: FrameGen,
    mask: StaticMask,
    cur_slice: u32,
    have_prev: bool,
    multiplier: u32,
    sharpness: f32,
}

impl HookCtx {
    fn new(gfx: Gfx, width: u32, height: u32, mult: u32, sharpness: f32) -> anyhow::Result<Self> {
        let copy_tex = util::create_texture(
            &gfx.device,
            width,
            height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            1,
            1,
            D3D11_BIND_SHADER_RESOURCE,
            D3D11_USAGE_DEFAULT,
            D3D11_CPU_ACCESS_FLAG(0),
        )?;
        let copy_srv = util::create_srv(&gfx.device, &util::cast_resource(&copy_tex))?;
        // Shaders are loaded from the directory next to the hook DLL or
        // `%BOOST_SHADERS%`; errors are logged and the hook passes through.
        let root = std::env::var_os("BOOST_SHADERS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("shaders"));
        let mut cache = boost_gfx::ShaderCache::new(root)?;
        let upscaler = Upscaler::new(&gfx, &mut cache, width, height)?;
        let flow = FlowPipeline::new(&gfx, &mut cache, width, height)?;
        let framegen = FrameGen::new(&gfx, &mut cache, width, height)?;
        let mask = StaticMask::new(&gfx, &mut cache, width, height)?;
        Ok(Self {
            gfx,
            width,
            height,
            copy_tex,
            copy_srv,
            upscaler,
            flow,
            framegen,
            mask,
            cur_slice: 0,
            have_prev: false,
            multiplier: mult.clamp(1, 8),
            sharpness,
        })
    }

    /// Render this game frame and copy the first output frame into the
    /// backbuffer. Returns the ordered list of outputs to present (the first
    /// one is already in the backbuffer).
    fn process(&mut self, backbuffer: &ID3D11Texture2D) -> anyhow::Result<Vec<FrameSource>> {
        let ctx = &self.gfx.context;
        unsafe {
            ctx.CopyResource(&self.copy_tex, backbuffer);
        }
        let have_prev = self.flow.update_luma(&self.gfx, &self.copy_srv)?;
        let mut out = Vec::with_capacity(8);
        if !have_prev || self.multiplier <= 1 {
            let slice = if self.have_prev {
                1 - self.cur_slice
            } else {
                0
            };
            self.upscaler.run(
                &self.gfx,
                &self.copy_srv,
                self.width,
                self.height,
                slice,
                self.sharpness,
            )?;
            self.cur_slice = slice;
            self.have_prev = true;
            copy_slice(&self.gfx, self.upscaler.output_tex(), slice, backbuffer, 0);
            out.push(FrameSource::Real);
            return Ok(out);
        }
        self.flow.compute_flow(&self.gfx)?;
        let a = self.cur_slice;
        let b = 1 - a;
        self.upscaler.run(
            &self.gfx,
            &self.copy_srv,
            self.width,
            self.height,
            b,
            self.sharpness,
        )?;
        self.framegen.generate(
            &self.gfx,
            GenMode::Interpolate,
            self.multiplier,
            self.upscaler.output_srv(),
            self.flow.flow_srv(),
            self.flow.conf_srv(),
            self.flow.prev_flow_srv(),
            self.mask.zero_srv(),
            self.flow.flow_size_f32(),
            self.flow.flow_scale(),
            a,
            b,
        )?;
        let gen_tex = framed_output_tex(&self.framegen)?;
        let mut first = true;
        for k in 0..(self.multiplier - 1) {
            if first {
                copy_slice(&self.gfx, &gen_tex, k, backbuffer, 0);
                first = false;
            }
            out.push(FrameSource::Generated(k));
        }
        if first {
            copy_slice(&self.gfx, self.upscaler.output_tex(), b, backbuffer, 0);
            out.push(FrameSource::Real);
        } else {
            out.push(FrameSource::Real);
        }
        self.cur_slice = b;
        Ok(out)
    }

    fn show(&mut self, src: &FrameSource, backbuffer: &ID3D11Texture2D) {
        if let FrameSource::Generated(k) = src {
            if let Ok(gen_tex) = framed_output_tex(&self.framegen) {
                copy_slice(&self.gfx, &gen_tex, *k, backbuffer, 0);
            }
        } else if let Ok(gen_tex) = framed_output_tex(&self.framegen) {
            let _ = gen_tex;
            copy_slice(
                &self.gfx,
                self.upscaler.output_tex(),
                self.cur_slice,
                backbuffer,
                0,
            );
        }
    }
}

fn framed_output_tex(fg: &FrameGen) -> anyhow::Result<ID3D11Texture2D> {
    util::cast_resource(fg.output_srv())
        .cast::<ID3D11Texture2D>()
        .map_err(Into::into)
}

fn copy_slice(
    gfx: &Gfx,
    src: &ID3D11Texture2D,
    slice: u32,
    dst: &ID3D11Texture2D,
    dst_subresource: u32,
) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        src.GetDesc(&mut desc);
        let boxx = D3D11_BOX {
            left: 0,
            top: 0,
            front: slice,
            right: desc.Width,
            bottom: desc.Height,
            back: slice + 1,
        };
        gfx.context
            .CopySubresourceRegion(dst, dst_subresource, 0, 0, 0, src, slice, Some(&boxx));
    }
}

fn init_ctx(swap: &IDXGISwapChain) -> anyhow::Result<Option<HookCtx>> {
    let backbuffer: ID3D11Texture2D = unsafe { swap.GetBuffer(0) }?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { backbuffer.GetDesc(&mut desc) };
    if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.Width < 16 || desc.Height < 16 {
        return Ok(None);
    }
    let device: ID3D11Device = unsafe { backbuffer.GetDevice() }?;
    let context = unsafe { device.GetImmediateContext() }?;
    let dxgi_dev: IDXGIDevice = device.cast()?;
    let adapter = unsafe { dxgi_dev.GetAdapter() }?;
    let factory: IDXGIFactory6 = unsafe { adapter.GetParent() }?;
    let adesc = unsafe { adapter.GetDesc() }?;
    let name = String::from_utf16_lossy(
        &adesc.Description[..adesc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(adesc.Description.len())],
    );
    let gfx = Gfx {
        device,
        context,
        factory,
        adapter,
        adapter_name: name,
        vendor_id: adesc.VendorId,
        device_id: adesc.DeviceId,
        dedicated_video_memory: adesc.DedicatedVideoMemory,
        feature_level: D3D_FEATURE_LEVEL_11_0,
    };
    let mult = std::env::var("BOOST_HOOK_MULT")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(2)
        .clamp(1, 8);
    let sharpness = std::env::var("BOOST_HOOK_SHARPNESS")
        .ok()
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.4)
        .clamp(0.0, 1.0);
    let ctx = HookCtx::new(gfx, desc.Width, desc.Height, mult, sharpness)?;
    tracing::info!(
        width = desc.Width,
        height = desc.Height,
        mult,
        "boost-hook present context ready"
    );
    Ok(Some(ctx))
}

fn process_swap(swap: &IDXGISwapChain) -> bool {
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> anyhow::Result<bool> {
        let mut guard = CTX
            .lock()
            .map_err(|_| anyhow::anyhow!("hook mutex poisoned"))?;
        let backbuffer: ID3D11Texture2D = unsafe { swap.GetBuffer(0) }?;
        if guard.is_none() {
            *guard = init_ctx(swap)?;
        }
        let Some(ctx) = guard.as_mut() else {
            return Ok(false);
        };
        let mut bdesc = D3D11_TEXTURE2D_DESC::default();
        unsafe { backbuffer.GetDesc(&mut bdesc) };
        if bdesc.Width != ctx.width || bdesc.Height != ctx.height {
            // Swapchain resized: rebuild lazily on the next Present.
            *guard = None;
            return Ok(false);
        }
        let frames = ctx.process(&backbuffer)?;
        // First frame is already in the backbuffer. Remaining generated
        // frames are presented by the caller; store them in a thread-local
        // queue via `PENDING` for the wrapper.
        PENDING.with(|q| {
            let mut q = q.borrow_mut();
            q.clear();
            q.extend(frames);
        });
        Ok(true)
    }));
    match result {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            tracing::warn!("boost-hook pass failed: {e:?}");
            false
        }
        Err(_) => {
            tracing::error!("boost-hook panic caught");
            false
        }
    }
}

use std::cell::RefCell;
thread_local! {
    static PENDING: RefCell<Vec<FrameSource>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn hooked_present(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
) -> HRESULT {
    let orig = ORIG_PRESENT.load(Ordering::Acquire);
    if orig.is_null() {
        return HRESULT(0x80004005u32 as i32);
    }
    let orig: PresentFn = std::mem::transmute(orig);
    if !this.is_null() && process_swap(&*(this as *const IDXGISwapChain)) {
        // Take pending frames out; the first is already in the backbuffer.
        let frames = PENDING.with(|q| std::mem::take(&mut *q.borrow_mut()));
        let mut result = orig(this, sync_interval, flags);
        if !frames.is_empty() {
            let swap = &*(this as *const IDXGISwapChain);
            for src in frames.iter().skip(1) {
                if let Ok(backbuffer) = swap.GetBuffer::<ID3D11Texture2D>(0) {
                    // Re-lock context to copy the generated slice.
                    if let Ok(mut guard) = CTX.lock() {
                        if let Some(ctx) = guard.as_mut() {
                            ctx.show(src, &backbuffer);
                        }
                    }
                    result = orig(this, sync_interval, flags);
                }
            }
        }
        // `frames[0]` (Real or Generated(0)) was copied by `process`.
        return result;
    }
    orig(this, sync_interval, flags)
}

unsafe extern "system" fn hooked_present1(
    this: *mut c_void,
    sync_interval: u32,
    flags: u32,
    params: *const DXGI_PRESENT_PARAMETERS,
) -> HRESULT {
    let orig = ORIG_PRESENT1.load(Ordering::Acquire);
    if orig.is_null() {
        return HRESULT(0x80004005u32 as i32);
    }
    let orig: Present1Fn = std::mem::transmute(orig);
    // Run the same processing path, then forward to the real Present1.
    if !this.is_null() {
        let _ = process_swap(&*(this as *const IDXGISwapChain));
        let frames = PENDING.with(|q| std::mem::take(&mut *q.borrow_mut()));
        if !frames.is_empty() {
            let swap = &*(this as *const IDXGISwapChain);
            for src in frames.iter().skip(1) {
                if let Ok(backbuffer) = swap.GetBuffer::<ID3D11Texture2D>(0) {
                    if let Ok(mut guard) = CTX.lock() {
                        if let Some(ctx) = guard.as_mut() {
                            ctx.show(src, &backbuffer);
                        }
                    }
                    let _ = orig(this, sync_interval, flags, params);
                }
            }
        }
    }
    orig(this, sync_interval, flags, params)
}

/// Create a throwaway swapchain, read the IDXGISwapChain vtable from it and
/// patch the Present/Present1 slots process-wide.
fn install_vtable_hook() -> anyhow::Result<()> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let hwnd = unsafe { GetDesktopWindow() };
    let desc = DXGI_SWAP_CHAIN_DESC {
        BufferDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_DESC {
            Width: 8,
            Height: 8,
            RefreshRate: windows::Win32::Graphics::Dxgi::Common::DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ScanlineOrdering:
                windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_SCANLINE_ORDER_UNSPECIFIED,
            Scaling: windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_SCALING_UNSPECIFIED,
        },
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        OutputWindow: HWND(hwnd.0),
        Windowed: BOOL(1),
        SwapEffect: windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT_DISCARD,
        Flags: 0,
    };
    let mut swap: Option<IDXGISwapChain> = None;
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut swap),
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let Some(swap) = swap else {
        anyhow::bail!("dummy swapchain creation returned null");
    };
    let this = swap.as_raw() as *const *const *const c_void;
    let vtable = unsafe { *this };
    let slot_p = unsafe { vtable.add(PRESENT_SLOT) as *mut *const c_void };
    let slot1_p = unsafe { vtable.add(PRESENT1_SLOT) as *mut *const c_void };
    let orig = unsafe { *slot_p };
    let orig1 = unsafe { *slot1_p };
    ORIG_PRESENT.store(orig as *mut c_void, Ordering::Release);
    ORIG_PRESENT1.store(orig1 as *mut c_void, Ordering::Release);
    let mut old = windows::Win32::System::Memory::PAGE_PROTECTION_FLAGS(0);
    unsafe {
        VirtualProtect(
            slot_p as *const c_void,
            std::mem::size_of::<*const c_void>(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        )?;
        *slot_p = hooked_present as *const c_void;
        *slot1_p = hooked_present1 as *const c_void;
        let mut dummy = windows::Win32::System::Memory::PAGE_PROTECTION_FLAGS(0);
        let _ = VirtualProtect(
            slot_p as *const c_void,
            std::mem::size_of::<*const c_void>(),
            old,
            &mut dummy,
        );
    }
    drop(swap);
    drop(context);
    drop(device);
    tracing::info!("boost-hook: Present/Present1 vtable patched");
    Ok(())
}

#[no_mangle]
pub extern "system" fn DllMain(_module: HMODULE, reason: u32, _reserved: *mut c_void) -> BOOL {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        if std::env::var("BOOST_HOOK").ok().as_deref() == Some("0") {
            ENABLED.store(false, Ordering::Relaxed);
        }
        // Install from a worker thread so we never do GPU work under the
        // loader lock.
        let _ = std::thread::Builder::new()
            .name("boost-hook-init".into())
            .spawn(|| {
                if let Err(e) = install_vtable_hook() {
                    tracing::error!("boost-hook install failed: {e:?}");
                }
            });
    }
    BOOL(1)
}
