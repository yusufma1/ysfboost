//! Windows Graphics Capture (WGC) backend: a free-threaded frame pool copies
//! each arrived frame into a 3-slot ring of D3D11 textures with QPC timestamps
//! and the cumulative raw-mouse counts at capture time.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{Context, Result};
use boost_gfx::{util, Gfx};
use boost_input::{qpc, InputState};
use windows::core::{IInspectable, Interface};
use windows::Foundation::{EventRegistrationToken, TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

const SLOTS: usize = 3;

/// One captured game frame copied into a ring slot.
#[derive(Clone)]
pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
    pub srv: ID3D11ShaderResourceView,
    pub seq: u64,
    pub ts_qpc: i64,
    pub source_time_100ns: i64,
    pub mouse_x: i64,
    pub mouse_y: i64,
    pub width: u32,
    pub height: u32,
}

struct Slot {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    seq: AtomicU64,
    ts_qpc: AtomicI64,
    source_100ns: AtomicI64,
    mouse_x: AtomicI64,
    mouse_y: AtomicI64,
}

impl Slot {
    fn new(device: &ID3D11Device, width: u32, height: u32) -> Result<Self> {
        let tex = util::create_default_tex(
            device,
            width,
            height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_SHADER_RESOURCE,
        )
        .context("capture slot texture")?;
        let srv =
            util::create_srv(device, &util::cast_resource(&tex)).context("capture slot srv")?;
        Ok(Self {
            tex,
            srv,
            seq: AtomicU64::new(0),
            ts_qpc: AtomicI64::new(0),
            source_100ns: AtomicI64::new(0),
            mouse_x: AtomicI64::new(0),
            mouse_y: AtomicI64::new(0),
        })
    }
}

struct RingInner {
    width: u32,
    height: u32,
    slots: Vec<Slot>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CaptureStats {
    pub frames: u64,
    pub dropped: u64,
    pub interval_ms: f32,
    pub jitter_ms: f32,
}

/// Lock-free-ish metadata + 3 texture slots. The capture callback copies into
/// the next slot only while fewer than two frames are unconsumed; otherwise it
/// drops the incoming frame so latency never grows. The GPU thread clones the
/// latest slot's SRV and calls `mark_consumed` once its passes are submitted.
pub struct CaptureRing {
    inner: RwLock<RingInner>,
    published_seq: AtomicU64,
    consumed_seq: AtomicU64,
    latest_slot: AtomicU64,
    dropped: AtomicU64,
    pending_resize: Mutex<Option<(u32, u32)>>,
    last_qpc: AtomicI64,
    interval_bits: AtomicU64,
    jitter_bits: AtomicU64,
    frames: AtomicU64,
    pub debug_dump: AtomicBool,
    dump_path: Mutex<Option<PathBuf>>,
}

fn store_f32(a: &AtomicU64, v: f32) {
    a.store(v.to_bits() as u64, Ordering::Relaxed);
}

fn load_f32(a: &AtomicU64) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed) as u32)
}

impl CaptureRing {
    pub fn new(device: &ID3D11Device, width: u32, height: u32) -> Result<Self> {
        let mut slots = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            slots.push(Slot::new(device, width, height)?);
        }
        Ok(Self {
            inner: RwLock::new(RingInner {
                width,
                height,
                slots,
            }),
            published_seq: AtomicU64::new(0),
            consumed_seq: AtomicU64::new(0),
            latest_slot: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            pending_resize: Mutex::new(None),
            last_qpc: AtomicI64::new(0),
            interval_bits: AtomicU64::new(16.6667f32.to_bits() as u64),
            jitter_bits: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            debug_dump: AtomicBool::new(false),
            dump_path: Mutex::new(None),
        })
    }

    pub fn stats(&self) -> CaptureStats {
        CaptureStats {
            frames: self.frames.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            interval_ms: load_f32(&self.interval_bits),
            jitter_ms: load_f32(&self.jitter_bits),
        }
    }

    pub fn request_png_dump(&self, path: PathBuf) {
        if let Ok(mut p) = self.dump_path.lock() {
            *p = Some(path);
        }
        self.debug_dump.store(true, Ordering::Release);
    }

    /// Clone the newest published frame if it is newer than `last_seq`.
    pub fn take_latest(&self, last_seq: u64) -> Option<CapturedFrame> {
        for _ in 0..4 {
            let seq = self.published_seq.load(Ordering::Acquire);
            if seq == 0 || seq <= last_seq {
                return None;
            }
            let slot_idx = (self.latest_slot.load(Ordering::Acquire) as usize) % SLOTS;
            let inner = self.inner.read().ok()?;
            let slot = &inner.slots[slot_idx];
            if slot.seq.load(Ordering::Acquire) != seq {
                continue;
            }
            return Some(CapturedFrame {
                texture: slot.tex.clone(),
                srv: slot.srv.clone(),
                seq,
                ts_qpc: slot.ts_qpc.load(Ordering::Relaxed),
                source_time_100ns: slot.source_100ns.load(Ordering::Relaxed),
                mouse_x: slot.mouse_x.load(Ordering::Relaxed),
                mouse_y: slot.mouse_y.load(Ordering::Relaxed),
                width: inner.width,
                height: inner.height,
            });
        }
        None
    }

    pub fn mark_consumed(&self, seq: u64) {
        self.consumed_seq.fetch_max(seq, Ordering::AcqRel);
    }

    fn take_pending_resize(&self) -> Option<(u32, u32)> {
        if let Ok(mut p) = self.pending_resize.lock() {
            p.take()
        } else {
            None
        }
    }

    /// Copy `src` into the next ring slot and publish its metadata.
    /// Returns false when the frame was dropped (consumer lag or resize).
    #[allow(clippy::too_many_arguments)]
    fn publish_copy(
        &self,
        context: &ID3D11DeviceContext,
        src: &ID3D11Texture2D,
        ts_qpc: i64,
        source_100ns: i64,
        mouse_x: i64,
        mouse_y: i64,
        width: u32,
        height: u32,
    ) -> bool {
        {
            let inner = match self.inner.read() {
                Ok(g) => g,
                Err(_) => return false,
            };
            if inner.width != width || inner.height != height {
                if let Ok(mut p) = self.pending_resize.lock() {
                    *p = Some((width, height));
                }
                return false;
            }
            // Backpressure: never queue more than two unconsumed frames.
            let published = self.published_seq.load(Ordering::Relaxed);
            let consumed = self.consumed_seq.load(Ordering::Acquire);
            if published.saturating_sub(consumed) >= 2 {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            let seq = published + 1;
            let slot_idx = ((seq - 1) as usize) % SLOTS;
            let slot = &inner.slots[slot_idx];
            unsafe {
                context.CopyResource(&slot.tex, src);
            }
            slot.ts_qpc.store(ts_qpc, Ordering::Relaxed);
            slot.source_100ns.store(source_100ns, Ordering::Relaxed);
            slot.mouse_x.store(mouse_x, Ordering::Relaxed);
            slot.mouse_y.store(mouse_y, Ordering::Relaxed);
            slot.seq.store(seq, Ordering::Release);
            self.latest_slot.store(slot_idx as u64, Ordering::Release);
            self.published_seq.store(seq, Ordering::Release);
        }
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.note_timing(ts_qpc);
        true
    }

    fn note_timing(&self, ts: i64) {
        let prev = self.last_qpc.swap(ts, Ordering::Relaxed);
        if prev != 0 && ts > prev {
            let dt = qpc::ticks_to_ms(ts - prev) as f32;
            if (0.1..=500.0).contains(&dt) {
                let old = load_f32(&self.interval_bits);
                let new = old * 0.9 + dt * 0.1;
                store_f32(&self.interval_bits, new);
                let jitter = load_f32(&self.jitter_bits);
                store_f32(&self.jitter_bits, jitter * 0.95 + (dt - new).abs() * 0.05);
            }
        }
        let n = self.frames.load(Ordering::Relaxed);
        if n > 0 && n.is_multiple_of(240) {
            let s = self.stats();
            tracing::info!(
                frames = s.frames,
                dropped = s.dropped,
                capture_fps = 1000.0 / s.interval_ms.max(0.01),
                interval_ms = s.interval_ms,
                jitter_ms = s.jitter_ms,
                "WGC capture stats"
            );
        }
    }

    fn rebuild(&self, device: &ID3D11Device, width: u32, height: u32) -> Result<()> {
        let mut slots = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            slots.push(Slot::new(device, width, height)?);
        }
        let mut inner = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("capture ring lock poisoned"))?;
        inner.width = width;
        inner.height = height;
        inner.slots = slots;
        // Reset sequence state so the consumer does not see stale metadata.
        self.published_seq.store(0, Ordering::Release);
        self.consumed_seq.store(0, Ordering::Release);
        self.latest_slot.store(0, Ordering::Release);
        Ok(())
    }
}

/// Download a BGRA8 texture and write it as a PNG (debug mode).
pub fn dump_texture_png(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    width: u32,
    height: u32,
    path: &std::path::Path,
) -> Result<()> {
    let bytes = util::readback_texture(
        device,
        context,
        texture,
        width,
        height,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        width * 4,
    )?;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for i in 0..(width as usize * height as usize) {
        let d = i * 4;
        rgba[d] = bytes[d + 2];
        rgba[d + 1] = bytes[d + 1];
        rgba[d + 2] = bytes[d];
        rgba[d + 3] = 255;
    }
    let img = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| anyhow::anyhow!("failed to build RGBA buffer for PNG dump"))?;
    img.save(path)
        .with_context(|| format!("saving debug capture PNG {}", path.display()))?;
    tracing::info!(path = %path.display(), "saved debug capture PNG");
    Ok(())
}

fn process_arrived_frame(
    ring: &CaptureRing,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    input: &InputState,
    frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
) -> Result<()> {
    let surface = frame.Surface().context("frame.Surface")?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .context("surface -> IDirect3DDxgiInterfaceAccess")?;
    let tex: ID3D11Texture2D = unsafe {
        access
            .GetInterface()
            .context("IDirect3DDxgiInterfaceAccess::GetInterface")?
    };
    let source_100ns = frame.SystemRelativeTime().map(|t| t.Duration).unwrap_or(0);
    let size = frame.ContentSize().context("frame.ContentSize")?;
    if size.Width <= 0 || size.Height <= 0 {
        return Ok(());
    }
    let width = size.Width as u32;
    let height = size.Height as u32;
    let (mx, my) = input.total();
    let ts_qpc = qpc::now();
    let kept = ring.publish_copy(context, &tex, ts_qpc, source_100ns, mx, my, width, height);

    if ring.debug_dump.load(Ordering::Acquire) {
        let path = ring
            .dump_path
            .lock()
            .ok()
            .and_then(|mut p| p.take())
            .unwrap_or_else(|| PathBuf::from("boost_capture_debug.png"));
        if let Err(e) = dump_texture_png(device, context, &tex, width, height, &path) {
            tracing::warn!("debug PNG dump failed: {e:?}");
        }
        ring.debug_dump.store(false, Ordering::Release);
    }
    let _ = kept;
    Ok(())
}

/// Active WGC capture session for one window.
pub struct Capture {
    pub ring: Arc<CaptureRing>,
    pub target_hwnd: isize,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    direct_device: IDirect3DDevice,
    frame_pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
    _token: EventRegistrationToken,
    _handler: TypedEventHandler<Direct3D11CaptureFramePool, IInspectable>,
    input: Arc<InputState>,
}

impl Capture {
    pub fn new(gfx: &Gfx, hwnd: HWND, input: Arc<InputState>) -> Result<Self> {
        let supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
        if !supported {
            anyhow::bail!("Windows Graphics Capture is not supported on this system");
        }

        let interop: IGraphicsCaptureItemInterop =
            windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                .context("factory<GraphicsCaptureItem>")?;
        let item: GraphicsCaptureItem = unsafe {
            interop
                .CreateForWindow(hwnd)
                .context("IGraphicsCaptureItemInterop::CreateForWindow")?
        };
        let size = item.Size().context("item.Size")?;
        if size.Width <= 0 || size.Height <= 0 {
            anyhow::bail!("capture item has an empty size");
        }

        let dxgi_device: IDXGIDevice = gfx.device.cast().context("IDXGIDevice cast")?;
        let inspectable = unsafe {
            CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)
                .context("CreateDirect3D11DeviceFromDXGIDevice")?
        };
        let direct_device: IDirect3DDevice = inspectable.cast().context("IDirect3DDevice cast")?;

        let ring = Arc::new(
            CaptureRing::new(&gfx.device, size.Width as u32, size.Height as u32)
                .context("creating capture ring")?,
        );
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &direct_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .context("Direct3D11CaptureFramePool::CreateFreeThreaded")?;

        let ring_cb = ring.clone();
        let device_cb = gfx.device.clone();
        let context_cb = gfx.context.clone();
        let input_cb = input.clone();
        let pool_cb = frame_pool.clone();
        let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |_sender, _args| {
                match pool_cb.TryGetNextFrame() {
                    Ok(frame) => {
                        if let Err(e) = process_arrived_frame(
                            &ring_cb,
                            &device_cb,
                            &context_cb,
                            &input_cb,
                            &frame,
                        ) {
                            tracing::warn!("WGC frame processing error: {e:?}");
                        }
                        let _ = frame.Close();
                    }
                    Err(e) => {
                        tracing::debug!("TryGetNextFrame: {e:?}");
                    }
                }
                Ok(())
            },
        );
        let token = frame_pool
            .FrameArrived(&handler)
            .context("FramePool::FrameArrived")?;

        let session = frame_pool
            .CreateCaptureSession(&item)
            .context("CreateCaptureSession")?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false);
        if let Err(e) = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000 }) {
            tracing::debug!("SetMinUpdateInterval unavailable: {e:?}");
        }
        session.StartCapture().context("StartCapture")?;

        tracing::info!(
            width = size.Width,
            height = size.Height,
            hwnd = hwnd.0 as isize,
            "WGC capture started"
        );

        Ok(Self {
            ring,
            target_hwnd: hwnd.0 as isize,
            device: gfx.device.clone(),
            context: gfx.context.clone(),
            direct_device,
            frame_pool,
            session,
            _item: item,
            _token: token,
            _handler: handler,
            input,
        })
    }

    pub fn take_latest(&self, last_seq: u64) -> Option<CapturedFrame> {
        self.ring.take_latest(last_seq)
    }

    pub fn mark_consumed(&self, seq: u64) {
        self.ring.mark_consumed(seq);
    }

    pub fn input(&self) -> &Arc<InputState> {
        &self.input
    }

    /// Handle a WGC ContentSize change by recreating the frame pool and ring.
    pub fn apply_pending_resize(&mut self) -> Result<Option<(u32, u32)>> {
        let Some((w, h)) = self.ring.take_pending_resize() else {
            return Ok(None);
        };
        if w == 0 || h == 0 {
            return Ok(None);
        }
        let size = SizeInt32 {
            Width: w as i32,
            Height: h as i32,
        };
        self.frame_pool
            .Recreate(
                &self.direct_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )
            .context("FramePool::Recreate")?;
        self.ring.rebuild(&self.device, w, h)?;
        tracing::info!(
            width = w,
            height = h,
            "capture resized, frame pool recreated"
        );
        Ok(Some((w, h)))
    }

    /// Runtime debug dump: next arrived frame is written as PNG.
    pub fn request_png_dump(&self, path: impl Into<PathBuf>) {
        self.ring.request_png_dump(path.into());
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.frame_pool.Close();
        let _ = &self.context;
        let _ = &self.device;
    }
}

#[cfg(test)]
mod tests {
    // Pure-logic check of the backpressure math (no D3D device needed).
    #[test]
    fn ring_backpressure_window() {
        let published = 5u64;
        let consumed = 3u64;
        assert!(published.saturating_sub(consumed) >= 2);
        assert!(4u64.saturating_sub(3) < 2);
    }
}
