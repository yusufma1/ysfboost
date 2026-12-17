//! Stats overlay (step 11): real/output FPS, capture-to-present latency,
//! per-pass GPU ms, frame-time graph, governor quality level, VRAM, Turbo
//! multiplier breakdown. All text is formatted into stack buffers so the
//! per-frame path performs no heap allocation.

use std::fmt::{self, Write as _};

use boost_gfx::PassTimer;
use boost_passes::overlay::Overlay;

pub const HISTORY: usize = 240;

/// Fixed-capacity string used for overlay lines (no heap allocation).
pub struct StackString<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackString<N> {
    pub fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for StackString<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Write for StackString<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let take = bytes.len().min(N.saturating_sub(self.len));
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

pub struct Stats {
    /// Output frame-time history in ms (ring buffer, newest at `hist_pos`).
    pub frame_ms: [f32; HISTORY],
    pub hist_pos: usize,
    pub output_fps: f32,
    pub real_fps: f32,
    pub capture_to_present_ms: f32,
    pub generated_fps: f32,
    pub shift_px: [f32; 2],
    pub vram_mb: u32,
    pub total_multiplier: f32,
    last_present_qpc: i64,
    fps_acc_ms: f32,
    fps_frames: u32,
    lat_acc_ms: f32,
    gen_acc: u32,
    frame_acc: u32,
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

impl Stats {
    pub fn new() -> Self {
        Self {
            frame_ms: [16.6667; HISTORY],
            hist_pos: 0,
            output_fps: 0.0,
            real_fps: 0.0,
            capture_to_present_ms: 0.0,
            generated_fps: 0.0,
            shift_px: [0.0, 0.0],
            vram_mb: 0,
            total_multiplier: 1.0,
            last_present_qpc: 0,
            fps_acc_ms: 0.0,
            fps_frames: 0,
            lat_acc_ms: 0.0,
            gen_acc: 0,
            frame_acc: 0,
        }
    }

    /// Record one presented output frame. `latency_ms` is capture-to-present
    /// for real frames and estimated capture-to-present for generated ones.
    pub fn note_present(&mut self, now_qpc: i64, latency_ms: f32, generated: bool) {
        if self.last_present_qpc != 0 && now_qpc > self.last_present_qpc {
            let dt_ms = boost_input::qpc::ticks_to_ms(now_qpc - self.last_present_qpc) as f32;
            if (0.1..=1000.0).contains(&dt_ms) {
                self.hist_pos = (self.hist_pos + 1) % HISTORY;
                self.frame_ms[self.hist_pos] = dt_ms;
            }
            self.fps_acc_ms += dt_ms;
            self.fps_frames += 1;
            self.frame_acc += 1;
            if generated {
                self.gen_acc += 1;
            }
        }
        self.last_present_qpc = now_qpc;
        if latency_ms > 0.0 {
            self.lat_acc_ms = self.lat_acc_ms * 0.9 + latency_ms * 0.1;
            self.capture_to_present_ms = self.lat_acc_ms;
        }
        if self.fps_acc_ms >= 500.0 && self.fps_frames > 0 {
            let fps = self.fps_frames as f32 * 1000.0 / self.fps_acc_ms;
            if self.output_fps <= 0.0 {
                self.output_fps = fps;
            } else {
                self.output_fps = self.output_fps * 0.5 + fps * 0.5;
            }
            let gen_ratio = self.gen_acc as f32 / self.frame_acc.max(1) as f32;
            self.generated_fps = self.output_fps * gen_ratio;
            self.fps_acc_ms = 0.0;
            self.fps_frames = 0;
            self.gen_acc = 0;
            self.frame_acc = 0;
        }
    }

    /// Draw the overlay: translucent panel, text lines and frame-time graph.
    pub fn draw(
        &self,
        overlay: &mut Overlay,
        dst_w: u32,
        _dst_h: u32,
        info: &OverlayInfo<'_>,
        timer: &PassTimer,
    ) {
        let w = dst_w as f32;
        let scale = (dst_w as f32 / 1920.0).clamp(0.75, 2.5) * 1.6;
        let line_h = 9.0 * scale;
        let pad = 8.0 * scale;
        let lines = 9;
        let graph_h = 60.0 * scale;
        let panel_h = pad * 2.0 + line_h * lines as f32 + graph_h;
        let panel_w = (w * 0.42).max(340.0 * scale);
        let x0 = 12.0 * scale;
        let y0 = 12.0 * scale;

        overlay.rect(x0, y0, panel_w, panel_h, [0.02, 0.02, 0.03, 0.72]);

        let mut y = y0 + pad;
        let mut buf = StackString::<160>::new();
        let white = [0.92, 0.95, 1.0, 1.0];
        let dim = [0.65, 0.72, 0.82, 1.0];
        let turquoise = [0.35, 0.95, 0.85, 1.0];

        // Line 1: title + mode
        let _ = write!(
            buf,
            "BOOST {}  MODE:{}",
            if info.turbo { "TURBO" } else { "ON" },
            info.mode
        );
        overlay.text(x0 + pad, y, scale, turquoise, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "REAL {} FPS  OUT {} FPS  GEN {} FPS",
            self.real_fps as u32, self.output_fps as u32, self.generated_fps as u32
        );
        overlay.text(x0 + pad, y, scale, white, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "CAPTURE->PRESENT {:.1} MS  SHIFT {:.1},{:.1} PX",
            self.capture_to_present_ms, self.shift_px[0], self.shift_px[1]
        );
        overlay.text(x0 + pad, y, scale, white, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "PRESET:{}  X{}  TOTAL {:.1}X  BOTTLENECK:{}",
            info.preset, info.multiplier, self.total_multiplier, info.bottleneck
        );
        overlay.text(x0 + pad, y, scale, dim, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "GPU {:.2} MS  VRAM {} MB  PX/COUNT {:.4}  CAL:{}",
            timer.total_ms(),
            self.vram_mb,
            info.px_per_count,
            if info.calibrated { "AUTO" } else { "MANUAL" }
        );
        overlay.text(x0 + pad, y, scale, dim, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "UPSCALE {:.2}  LUMA {:.2}  FLOW {:.2}  INTERP {:.2}  WARP {:.2}  PRESENT {:.2}",
            timer.pass_ms("upscale"),
            timer.pass_ms("luma"),
            timer.pass_ms("flow"),
            timer.pass_ms("interp"),
            timer.pass_ms("warp"),
            timer.pass_ms("present"),
        );
        overlay.text(x0 + pad, y, scale, dim, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "MASK {:.2}  DEBUG:{}  GOV:{}",
            timer.pass_ms("mask"),
            info.debug,
            info.governor_last
        );
        overlay.text(x0 + pad, y, scale, dim, buf.as_str());
        y += line_h;

        buf = StackString::new();
        let _ = write!(
            buf,
            "TURBO x{:.2} RES x{} GEN x{}",
            info.resolution_gain, info.resolution_scale_pct, info.multiplier
        );
        overlay.text(x0 + pad, y, scale, dim, buf.as_str());
        y += line_h;

        // Frame-time graph (last 240 output frames). Bars are clipped to 0..50 ms.
        y += line_h * 0.25;
        let gx = x0 + pad;
        let gw = panel_w - pad * 2.0;
        let gy = y;
        overlay.rect(gx, gy, gw, graph_h, [0.0, 0.0, 0.0, 0.55]);
        // 16.7 ms reference line.
        let ref_frac: f32 = (16.6667f32 / 50.0).clamp(0.0, 1.0);
        let ref_y = gy + graph_h * (1.0 - ref_frac);
        overlay.rect(gx, ref_y, gw, 1.0, [0.4, 0.45, 0.55, 0.6]);
        let bar_w = (gw / HISTORY as f32).max(1.0);
        for i in 0..HISTORY {
            let idx = (self.hist_pos + 1 + i) % HISTORY;
            let ms = self.frame_ms[idx];
            let frac = (ms / 50.0).clamp(0.0, 1.0);
            let bh = graph_h * frac;
            let color = if ms > 20.0 {
                [1.0, 0.35, 0.3, 0.9]
            } else if ms > 17.2 {
                [1.0, 0.85, 0.3, 0.85]
            } else {
                [0.3, 0.9, 0.7, 0.85]
            };
            overlay.rect(gx + i as f32 * bar_w, gy + graph_h - bh, bar_w, bh, color);
        }
        // Labels.
        buf = StackString::new();
        let _ = write!(buf, "50MS TOP / 16.7MS LINE");
        overlay.text(gx, gy + graph_h + 2.0, scale * 0.85, dim, buf.as_str());
    }
}

/// Per-frame status strings/numbers shown by the overlay.
pub struct OverlayInfo<'a> {
    pub mode: &'a str,
    pub preset: &'a str,
    pub multiplier: u32,
    pub turbo: bool,
    pub bottleneck: &'a str,
    pub debug: &'a str,
    pub governor_last: &'a str,
    pub px_per_count: f32,
    pub calibrated: bool,
    pub resolution_gain: f32,
    pub resolution_scale_pct: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_string_never_grows() {
        let mut s = StackString::<8>::new();
        let _ = write!(s, "abcdefghijkl");
        assert_eq!(s.as_str(), "abcdefgh");
    }

    #[test]
    fn stats_tracks_fps_and_history() {
        let mut st = Stats::new();
        let freq = boost_input::qpc::frequency();
        for i in 1..=60 {
            st.note_present(i * freq / 60, 5.0, i % 2 == 0);
        }
        assert!(st.output_fps > 55.0 && st.output_fps < 65.0);
        assert!(st.capture_to_present_ms > 0.0);
    }
}
