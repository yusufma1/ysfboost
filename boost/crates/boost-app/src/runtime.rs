//! Runtime core: owns the capture session, GPU pass pipeline, Hotkeys, config
//! hot reload, pacer/governor and the stats overlay. The winit event loop calls
//! `Runtime::tick()` continuously; every tick presents at most one output
//! frame (real or generated) with late-warp and overlay.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use boost_capture::{Capture, CapturedFrame};
use boost_gfx::{util, Gfx, PassTimer, ShaderCache, SwapChain};
use boost_input::raw_mouse::RawMouse;
use boost_input::{cursor_state, qpc, InputState, MouseCalibrator};
use boost_passes::debugview::{DebugMode, DebugView};
use boost_passes::flow::FlowPipeline;
use boost_passes::framegen::{FrameGen, GenMode};
use boost_passes::governor::{
    budget_for_gpu, pick_multiplier_for_refresh, Governor, GovernorAction,
};
use boost_passes::mask::StaticMask;
use boost_passes::overlay::Overlay;
use boost_passes::pacer::Pacer;
use boost_passes::present::Presenter;
use boost_passes::upscale::{UpscalePreset, Upscaler};
use boost_passes::warp::Warper;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16_SINT;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::config::{Config, ConfigWatcher, EffectiveConfig, LatencyMode};
use crate::hotkeys::{Action, Hotkeys};
use crate::stats::{OverlayInfo, StackString, Stats};
use crate::tray::TrayIcon;
use crate::winutil;

/// Source pixels per flow unit (flow is stored in quarter-res / L1 pixels).
const FLOW_SRC_PX_PER_UNIT: f32 = 4.0;
/// Calibrate auto px/count every N source frames.
const CALIB_INTERVAL: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Real,
    Gen(u32),
}

/// All GPU passes at the current source/destination sizes. Rebuilt only on
/// init or resize (never in the steady-state present loop).
pub struct Pipeline {
    pub src_w: u32,
    pub src_h: u32,
    pub upscaler: Upscaler,
    pub flow: FlowPipeline,
    pub framegen: FrameGen,
    pub mask: StaticMask,
    pub warp: Warper,
    pub presenter: Presenter,
    pub debug: DebugView,
    pub overlay: Overlay,
    pub timer: PassTimer,
    pub calib_staging: ID3D11Texture2D,
    pub calib_flow_w: u32,
    pub calib_flow_h: u32,
    /// Which slice of the upscaler 2-slice array holds the newest frame.
    pub cur_slice: u32,
    /// Per-pair output schedule (fixed array, no allocation).
    pub schedule: [StepKind; 8],
    pub schedule_len: usize,
    pub schedule_pos: usize,
    pub current: StepKind,
    pub current_valid: bool,
    pub pair_m: u32,
}

impl Pipeline {
    pub fn new(
        gfx: &Gfx,
        cache: &mut ShaderCache,
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
    ) -> Result<Self> {
        let src_w = src_w.max(16);
        let src_h = src_h.max(16);
        let dst_w = dst_w.max(16);
        let dst_h = dst_h.max(16);
        let upscaler =
            Upscaler::new(gfx, cache, dst_w, dst_h).context("creating upscaler (EASU/RCAS)")?;
        let flow = FlowPipeline::new(gfx, cache, src_w, src_h).context("creating flow pipeline")?;
        let (calib_flow_w, calib_flow_h) = flow.flow_dims();
        let framegen =
            FrameGen::new(gfx, cache, dst_w, dst_h).context("creating frame generator")?;
        let mask = StaticMask::new(gfx, cache, dst_w, dst_h).context("creating static mask")?;
        let warp = Warper::new(gfx, cache, dst_w, dst_h).context("creating late warp")?;
        let presenter = Presenter::new(gfx, cache).context("creating presenter")?;
        let debug = DebugView::new(gfx, cache, dst_w, dst_h).context("creating debug view")?;
        let overlay = Overlay::new(gfx, cache).context("creating overlay")?;
        let timer = PassTimer::new(&gfx.device).context("creating pass timer")?;
        let calib_staging = util::create_staging_texture(
            &gfx.device,
            calib_flow_w.max(1),
            calib_flow_h.max(1),
            DXGI_FORMAT_R16G16_SINT,
        )
        .context("creating flow calibration staging texture")?;

        Ok(Self {
            src_w,
            src_h,
            upscaler,
            flow,
            framegen,
            mask,
            warp,
            presenter,
            debug,
            overlay,
            timer,
            calib_staging,
            calib_flow_w,
            calib_flow_h,
            cur_slice: 0,
            schedule: [StepKind::Real; 8],
            schedule_len: 0,
            schedule_pos: 0,
            current: StepKind::Real,
            current_valid: false,
            pair_m: 1,
        })
    }
}

pub struct Runtime {
    pub gfx: Gfx,
    pub cache: ShaderCache,
    pub swap: SwapChain,
    pub input: Arc<InputState>,
    pub raw_mouse: RawMouse,
    pub overlay_hwnd: HWND,
    pub overlay_origin: (i32, i32),
    pub target_hwnd: Option<HWND>,
    pub capture: Option<Capture>,
    pub pipeline: Option<Pipeline>,
    pub config: Config,
    pub watcher: ConfigWatcher,
    pub eff: EffectiveConfig,
    pub process_name: Option<String>,
    pub boost_enabled: bool,
    pub turbo_on: bool,
    pub config_turbo: bool,
    pub preset_override: Option<UpscalePreset>,
    pub multiplier_override: Option<u32>,
    pub warp_override: Option<bool>,
    pub stats_visible: bool,
    pub debug_mode: DebugMode,
    pub governor: Governor,
    pub pacer: Pacer,
    pub calibrator: MouseCalibrator,
    pub stats: Stats,
    pub hotkeys: Hotkeys,
    pub tray: Option<TrayIcon>,
    pub quit_requested: bool,
    pub last_target_scan_ms: f64,
    pub saved_rect: Option<RECT>,
    pub saved_rect_hwnd: Option<HWND>,
    pub overlay_shown: bool,
    pub debug_png_path: Option<PathBuf>,
    pub debug_png_requested: bool,
    pub refresh_hz: f32,
    pub last_seq: u64,
    pub flow_valid: bool,
    pub mask_valid: bool,
    pub pair_b_qpc: i64,
    pub pair_interval_ms: f32,
    pub flow_pairs: u64,
    pub last_calib_mouse: (i64, i64),
    pub last_autocap_ms: f64,
    pub last_vram_ms: f64,
    pub last_frame_err_log_ms: f64,
}

impl Runtime {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        gfx: Gfx,
        cache: ShaderCache,
        swap: SwapChain,
        overlay_hwnd: HWND,
        overlay_origin: (i32, i32),
        config_path: PathBuf,
        config: Config,
        debug_png_path: Option<PathBuf>,
    ) -> Result<Self> {
        let raw_mouse = RawMouse::start();
        let input = raw_mouse.state();
        let hotkeys = Hotkeys::register().unwrap_or_else(|e| {
            tracing::warn!("global hotkeys unavailable: {e:?}");
            // A disconnected channel keeps try_recv returning None.
            let (_tx, rx) = std::sync::mpsc::channel();
            Hotkeys::from_receiver(rx)
        });
        let tray_cfg = config_path.clone();
        let tray = match TrayIcon::start(tray_cfg) {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!("tray icon unavailable: {e:?}");
                None
            }
        };
        let watcher = ConfigWatcher::new(&config_path);
        let refresh_hz = winutil::display_refresh_hz();
        let budget = budget_for_gpu(&gfx.adapter_name);
        let eff = config.effective(None);
        let turbo_on = eff.turbo_enabled;
        let governor = Governor::new(budget, eff.preset, eff.multiplier, 8);
        let mut rt = Self {
            gfx,
            cache,
            swap,
            input,
            raw_mouse,
            overlay_hwnd,
            overlay_origin,
            target_hwnd: None,
            capture: None,
            pipeline: None,
            config,
            watcher,
            eff,
            process_name: None,
            boost_enabled: true,
            turbo_on,
            config_turbo: turbo_on,
            preset_override: None,
            multiplier_override: None,
            warp_override: None,
            stats_visible: true,
            debug_mode: DebugMode::Off,
            governor,
            pacer: Pacer::new(),
            calibrator: MouseCalibrator::new(),
            stats: Stats::new(),
            hotkeys,
            tray,
            quit_requested: false,
            last_target_scan_ms: 0.0,
            saved_rect: None,
            saved_rect_hwnd: None,
            overlay_shown: false,
            debug_png_path,
            debug_png_requested: false,
            refresh_hz,
            last_seq: 0,
            flow_valid: false,
            mask_valid: false,
            pair_b_qpc: 0,
            pair_interval_ms: 16.6667,
            flow_pairs: 0,
            last_calib_mouse: (0, 0),
            last_autocap_ms: 0.0,
            last_vram_ms: 0.0,
            last_frame_err_log_ms: 0.0,
        };
        // Auto-attach when config.toml names a target window.
        if !rt.eff.target_window_title.trim().is_empty() {
            if let Some(h) = winutil::find_window_by_title(&rt.eff.target_window_title) {
                if let Err(e) = rt.set_target(h) {
                    tracing::warn!("auto-attach failed: {e:?}");
                }
            }
        }
        Ok(rt)
    }

    pub fn wants_overlay_visible(&self) -> bool {
        self.boost_enabled && self.target_hwnd.is_some()
    }

    fn current_preset(&self) -> UpscalePreset {
        self.governor.preset
    }

    fn current_multiplier(&self) -> u32 {
        self.governor.multiplier.clamp(1, 8)
    }

    fn warp_enabled(&self) -> bool {
        self.warp_override.unwrap_or(self.eff.late_warp)
    }

    /// Effective RCAS sharpness: slightly higher at lower presets so low-res
    /// sources stay crisp (docs/02 quality guard).
    fn effective_sharpness(&self) -> f32 {
        let base = self.eff.sharpness.clamp(0.0, 1.0);
        let low_scale_boost = (1.0 - self.current_preset().scale()).clamp(0.0, 0.7) * 0.18;
        (base + low_scale_boost).clamp(0.0, 1.0)
    }

    fn px_per_count(&self) -> (f32, bool) {
        if self.eff.px_per_count > 0.0 {
            (self.eff.px_per_count, false)
        } else {
            (self.calibrator.estimate().unwrap_or(0.0), true)
        }
    }

    fn sync_from_config(&mut self) {
        let eff = self
            .config
            .effective_with_turbo(self.process_name.as_deref(), Some(self.turbo_on));
        let desired_preset = self.preset_override.unwrap_or(eff.preset);
        let desired_mult = self
            .multiplier_override
            .unwrap_or(eff.multiplier)
            .clamp(1, 8);
        self.governor.budget_ms = budget_for_gpu(&self.gfx.adapter_name);
        self.governor.max_multiplier = if eff.turbo_enabled {
            eff.turbo_framegen_multiplier.clamp(1, 8)
        } else {
            8
        };
        self.governor.preset = desired_preset;
        self.governor.multiplier = desired_mult;
        self.eff = eff;
    }

    pub fn set_target(&mut self, hwnd: HWND) -> Result<()> {
        self.restore_game_window();
        self.capture = None;
        self.pipeline = None;
        self.target_hwnd = Some(hwnd);
        self.last_seq = 0;
        self.flow_valid = false;
        self.mask_valid = false;
        self.boost_enabled = true;
        self.process_name = winutil::process_name_for_window(hwnd);
        let file_eff = self.config.effective(self.process_name.as_deref());
        self.config_turbo = file_eff.turbo_enabled;
        self.turbo_on = file_eff.turbo_enabled;
        self.preset_override = None;
        self.multiplier_override = None;
        self.pacer = Pacer::new();
        self.calibrator.reset();
        self.sync_from_config();
        self.apply_turbo_resize();
        tracing::info!(
            hwnd = hwnd.0 as isize,
            title = %winutil::window_title_of(hwnd),
            process = ?self.process_name,
            "capture target selected"
        );
        Ok(())
    }

    fn apply_turbo_resize(&mut self) {
        let Some(hwnd) = self.target_hwnd else {
            return;
        };
        if !self.turbo_on || !self.eff.auto_resize_game_window {
            self.restore_game_window();
            return;
        }
        if !winutil::is_window(hwnd) {
            return;
        }
        let new_w = (self.swap.width as f32 * self.eff.resolution_scale)
            .round()
            .max(64.0) as i32;
        let new_h = (self.swap.height as f32 * self.eff.resolution_scale)
            .round()
            .max(64.0) as i32;
        if self.saved_rect.is_none() || self.saved_rect_hwnd != Some(hwnd) {
            let Some(rect) = winutil::window_rect(hwnd) else {
                return;
            };
            if winutil::set_window_rect(hwnd, rect.left, rect.top, new_w, new_h) {
                self.saved_rect = Some(rect);
                self.saved_rect_hwnd = Some(hwnd);
                tracing::info!(
                    width = new_w,
                    height = new_h,
                    original =
                        format_args!("{}x{}", rect.right - rect.left, rect.bottom - rect.top),
                    "Turbo: resized game window (set game internal resolution to match if fixed)"
                );
            }
        } else {
            let rect = self.saved_rect.unwrap_or_default();
            winutil::set_window_rect(hwnd, rect.left, rect.top, new_w, new_h);
        }
    }

    fn restore_game_window(&mut self) {
        if let (Some(rect), Some(hwnd)) = (self.saved_rect.take(), self.saved_rect_hwnd.take()) {
            if winutil::is_window(hwnd) {
                winutil::set_window_rect(
                    hwnd,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                );
                tracing::info!("restored original game window size");
            }
        }
    }

    fn ensure_capture(&mut self) -> Result<()> {
        if self.capture.is_some() {
            return Ok(());
        }
        let Some(hwnd) = self.target_hwnd else {
            return Ok(());
        };
        if !winutil::is_window(hwnd) {
            tracing::warn!("capture target window closed; waiting for Ctrl+Alt+B");
            self.target_hwnd = None;
            self.pipeline = None;
            self.restore_game_window();
            return Ok(());
        }
        match Capture::new(&self.gfx, hwnd, self.input.clone()) {
            Ok(cap) => {
                self.capture = Some(cap);
                self.last_seq = 0;
                self.flow_valid = false;
                self.mask_valid = false;
            }
            Err(e) => {
                let now_ms = qpc::now_ms();
                if now_ms - self.last_frame_err_log_ms > 2000.0 {
                    self.last_frame_err_log_ms = now_ms;
                    tracing::error!("starting capture failed: {e:?}");
                }
            }
        }
        Ok(())
    }

    fn rebuild_pipeline(&mut self, src_w: u32, src_h: u32) -> Result<()> {
        let dst_w = self.swap.width.max(16);
        let dst_h = self.swap.height.max(16);
        let pipe = Pipeline::new(&self.gfx, &mut self.cache, src_w, src_h, dst_w, dst_h)?;
        self.pipeline = Some(pipe);
        self.flow_valid = false;
        self.mask_valid = false;
        tracing::info!(src_w, src_h, dst_w, dst_h, "pass pipeline created");
        Ok(())
    }

    pub fn resize_dst(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || (width == self.swap.width && height == self.swap.height) {
            return Ok(());
        }
        self.swap.resize(&self.gfx, width, height)?;
        if let Some(pipe) = &self.pipeline {
            let (sw, sh) = (pipe.src_w, pipe.src_h);
            self.rebuild_pipeline(sw, sh)?;
        }
        Ok(())
    }

    fn poll_config(&mut self, now_ms: f64) {
        let Some(cfg) = self.watcher.poll(now_ms) else {
            return;
        };
        tracing::info!("config.toml reloaded live");
        self.config = cfg;
        let file_eff = self.config.effective(self.process_name.as_deref());
        if file_eff.turbo_enabled != self.config_turbo {
            self.config_turbo = file_eff.turbo_enabled;
            self.turbo_on = file_eff.turbo_enabled;
        }
        // Live edits win over earlier hotkey cycle overrides.
        self.preset_override = None;
        self.multiplier_override = None;
        self.warp_override = None;
        self.sync_from_config();
        self.apply_turbo_resize();
    }

    fn drain_hotkeys(&mut self) -> Result<()> {
        while let Some(action) = self
            .hotkeys
            .try_recv()
            .or_else(|| self.tray.as_ref().and_then(|t| t.try_recv()))
        {
            match action {
                Action::ToggleBoost => {
                    let fg = unsafe { GetForegroundWindow() };
                    let is_target = self.target_hwnd == Some(fg);
                    if !is_target && !fg.0.is_null() && fg != self.overlay_hwnd {
                        self.set_target(fg)?;
                    } else if self.target_hwnd.is_none() {
                        if let Some(h) =
                            winutil::find_window_by_title(&self.eff.target_window_title)
                        {
                            self.set_target(h)?;
                        }
                    } else if self.target_hwnd.is_some() {
                        self.boost_enabled = !self.boost_enabled;
                        if self.boost_enabled {
                            self.apply_turbo_resize();
                        } else {
                            self.restore_game_window();
                            self.capture = None;
                            self.pipeline = None;
                        }
                        tracing::info!(enabled = self.boost_enabled, "Boost toggled");
                    }
                }
                Action::ToggleEnabled => {
                    self.boost_enabled = !self.boost_enabled;
                    if self.boost_enabled {
                        self.apply_turbo_resize();
                    } else {
                        self.restore_game_window();
                        self.capture = None;
                        self.pipeline = None;
                    }
                    tracing::info!(enabled = self.boost_enabled, "Boost toggled");
                }
                Action::Quit => {
                    self.quit_requested = true;
                    tracing::info!("quit requested");
                }
                Action::CycleMultiplier => {
                    let choices: &[u32] = if self.turbo_on {
                        &[1, 2, 3, 4, 6, 8]
                    } else {
                        &[1, 2, 3, 4]
                    };
                    let cur = self.current_multiplier();
                    let next = choices
                        .iter()
                        .copied()
                        .find(|&v| v > cur)
                        .unwrap_or(choices[0]);
                    self.multiplier_override = Some(next);
                    self.governor.multiplier = next;
                    tracing::info!(multiplier = next, "frame-gen multiplier");
                }
                Action::CyclePreset => {
                    let cur = self.current_preset();
                    let next = match cur {
                        UpscalePreset::Quality => UpscalePreset::Balanced,
                        UpscalePreset::Balanced => UpscalePreset::Performance,
                        UpscalePreset::Performance => UpscalePreset::UltraPerf,
                        UpscalePreset::UltraPerf => {
                            if self.turbo_on {
                                UpscalePreset::Turbo
                            } else {
                                UpscalePreset::Quality
                            }
                        }
                        UpscalePreset::Turbo => {
                            if self.turbo_on {
                                UpscalePreset::TurboExtreme
                            } else {
                                UpscalePreset::Quality
                            }
                        }
                        UpscalePreset::TurboExtreme => UpscalePreset::Quality,
                    };
                    self.preset_override = Some(next);
                    self.governor.preset = next;
                    tracing::info!(preset = next.name(), "upscale preset");
                }
                Action::ToggleWarp => {
                    let cur = self.warp_enabled();
                    self.warp_override = Some(!cur);
                    tracing::info!(late_warp = !cur, "late warp toggled");
                }
                Action::CycleDebug => {
                    self.debug_mode = self.debug_mode.next();
                    tracing::info!(mode = self.debug_mode.name(), "debug view");
                }
                Action::ToggleStats => {
                    self.stats_visible = !self.stats_visible;
                    tracing::info!(stats = self.stats_visible, "stats overlay toggled");
                }
                Action::ToggleTurbo => {
                    self.turbo_on = !self.turbo_on;
                    self.preset_override = None;
                    self.multiplier_override = None;
                    self.sync_from_config();
                    if self.turbo_on {
                        self.apply_turbo_resize();
                    } else {
                        self.restore_game_window();
                    }
                    tracing::info!(
                        turbo = self.turbo_on,
                        scale = self.eff.resolution_scale,
                        multiplier = self.eff.turbo_framegen_multiplier,
                        "Turbo toggled"
                    );
                }
            }
        }
        Ok(())
    }

    /// Show the click-through overlay only while Boost is actively mirroring a
    /// target. When hidden the game is visible directly (normal desktop flip)
    /// and the overlay cannot intercept anything.
    fn sync_overlay_visibility(&mut self) {
        let want = self.wants_overlay_visible();
        if want == self.overlay_shown {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};
        unsafe {
            let _ = ShowWindow(
                self.overlay_hwnd,
                if want { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
        }
        self.overlay_shown = want;
    }

    pub fn quit_requested(&self) -> bool {
        self.quit_requested
    }

    /// One present-loop iteration. Returns true when an output frame was
    /// presented (the caller may sleep briefly when false).
    pub fn tick(&mut self) -> Result<bool> {
        let now_ms = qpc::now_ms();
        self.poll_config(now_ms);
        self.drain_hotkeys()?;

        if let Some(hwnd) = self.target_hwnd {
            if !winutil::window_exists_and_visible(hwnd) {
                tracing::warn!("capture target closed or hidden");
                self.restore_game_window();
                self.target_hwnd = None;
                self.capture = None;
                self.pipeline = None;
                self.last_target_scan_ms = 0.0;
            }
        }
        if self.target_hwnd.is_none()
            && !self.eff.target_window_title.trim().is_empty()
            && now_ms - self.last_target_scan_ms >= 1000.0
        {
            self.last_target_scan_ms = now_ms;
            if let Some(h) = winutil::find_window_by_title(&self.eff.target_window_title) {
                if let Err(e) = self.set_target(h) {
                    tracing::warn!("auto-attach failed: {e:?}");
                }
            }
        }
        self.sync_overlay_visibility();
        if !self.wants_overlay_visible() {
            return Ok(false);
        }
        self.ensure_capture()?;
        if self.capture.is_none() {
            return Ok(false);
        }

        // Vblank/frame-latency gate at the top of the present loop (step 08).
        self.swap.wait();
        let now_qpc = qpc::now();
        let now_ms = qpc::ticks_to_ms(now_qpc);

        // Capture resize check (WGC ContentSize changed).
        let pending_resize = match self.capture.as_mut() {
            Some(cap) => cap.apply_pending_resize()?,
            None => None,
        };
        if let Some((w, h)) = pending_resize {
            self.rebuild_pipeline(w, h)?;
            self.last_seq = 0;
        }

        // Debug PNG dump request (--debug-png path): ask capture for one frame.
        if let Some(path) = &self.debug_png_path {
            if !self.debug_png_requested {
                if let Some(cap) = &self.capture {
                    cap.request_png_dump(path.clone());
                    self.debug_png_requested = true;
                }
            }
        }

        // New captured frame?
        let frame = self
            .capture
            .as_ref()
            .and_then(|cap| cap.take_latest(self.last_seq));

        if let Some(frame) = frame {
            let start_timer = {
                let need_pipeline = match &self.pipeline {
                    Some(p) => p.src_w != frame.width.max(16) || p.src_h != frame.height.max(16),
                    None => true,
                };
                if need_pipeline {
                    self.rebuild_pipeline(frame.width, frame.height)?;
                }
                if let Some(pipe) = self.pipeline.as_mut() {
                    pipe.timer.begin_frame(&self.gfx.context);
                    true
                } else {
                    false
                }
            };
            if start_timer {
                self.ingest_frame(frame, now_ms)?;
            }
        } else if let Some(pipe) = self.pipeline.as_mut() {
            pipe.timer.begin_frame(&self.gfx.context);
        }

        if self.pipeline.is_none() {
            self.present_waiting()?;
            return Ok(true);
        }

        self.advance_autocap_and_vram(now_ms);

        let presented = self.render_output(now_qpc)?;
        Ok(presented)
    }

    fn advance_autocap_and_vram(&mut self, now_ms: f64) {
        if self.turbo_on
            && self.eff.auto_cap_to_refresh
            && self.multiplier_override.is_none()
            && now_ms - self.last_autocap_ms >= 500.0
        {
            self.last_autocap_ms = now_ms;
            let real_fps = self.pacer.real_fps();
            if real_fps > 5.0 {
                let m = pick_multiplier_for_refresh(
                    self.refresh_hz,
                    real_fps,
                    self.eff.turbo_framegen_multiplier,
                );
                if m >= 1 && m != self.governor.multiplier {
                    self.governor.multiplier = m;
                    tracing::debug!(
                        multiplier = m,
                        real_fps,
                        refresh = self.refresh_hz,
                        "auto-cap adjusted multiplier"
                    );
                }
            }
        }
        if now_ms - self.last_vram_ms >= 1000.0 {
            self.last_vram_ms = now_ms;
            self.stats.vram_mb = winutil::vram_used_mb(&self.gfx);
        }
    }

    fn ingest_frame(&mut self, frame: CapturedFrame, now_ms: f64) -> Result<()> {
        let gfx = &self.gfx;
        let ctx = &gfx.context;
        let src_w = frame.width.max(16);
        let src_h = frame.height.max(16);
        let sharpness = self.effective_sharpness();
        let hud = self.eff.hud_protection;
        let mult = self.current_multiplier();
        let latency_mode = self.eff.latency_mode;
        let interpolate = latency_mode == LatencyMode::Interpolate;

        let pacer_sample = self.pacer.note_capture(now_ms);
        let stutter = self.pacer.stutter;
        self.stats.real_fps = self.pacer.real_fps();
        let _ = pacer_sample;

        // Feed flow for the calibration every N pairs (fixed-point units ->
        // source pixels, and flow is negated to match mouse pan direction).
        let mut calibrate_now = false;
        let mouse_delta = (
            frame.mouse_x - self.last_calib_mouse.0,
            frame.mouse_y - self.last_calib_mouse.1,
        );

        let action = {
            let pipe = self
                .pipeline
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("pipeline missing during ingest"))?;
            let Pipeline {
                timer,
                flow,
                upscaler,
                framegen,
                mask,
                cur_slice,
                schedule_len,
                schedule_pos,
                current_valid,
                ..
            } = pipe;

            // 1. Luma + pyramid for the newest frame B.
            timer.begin_pass(ctx, "luma");
            let have_prev = flow.update_luma(gfx, &frame.srv)?;
            timer.end_pass(ctx);

            let mut new_schedule = [StepKind::Real; 8];
            let mut new_len = 0usize;
            if !have_prev {
                // First frame: just upscale into slice 0 and show it.
                timer.begin_pass(ctx, "upscale");
                upscaler.run(gfx, &frame.srv, src_w, src_h, 0, sharpness)?;
                timer.end_pass(ctx);
                *cur_slice = 0;
                new_schedule[0] = StepKind::Real;
                new_len = 1;
                self.flow_valid = false;
                self.mask_valid = false;
                self.pair_interval_ms = 16.6667;
            } else {
                // 2. Flow A -> B (and B -> A for confidence).
                timer.begin_pass(ctx, "flow");
                flow.compute_flow(gfx)?;
                timer.end_pass(ctx);
                self.flow_pairs = self.flow_pairs.wrapping_add(1);

                // 3. Upscale B into the other slice.
                let a = *cur_slice;
                let b = 1 - a;
                timer.begin_pass(ctx, "upscale");
                upscaler.run(gfx, &frame.srv, src_w, src_h, b, sharpness)?;
                timer.end_pass(ctx);

                // 4. Static HUD mask for this pair.
                if hud {
                    timer.begin_pass(ctx, "mask");
                    mask.run(
                        gfx,
                        upscaler.output_srv(),
                        flow.flow_srv(),
                        flow.flow_size_f32(),
                        flow.flow_scale(),
                        a,
                        b,
                    )?;
                    timer.end_pass(ctx);
                    self.mask_valid = true;
                } else {
                    self.mask_valid = false;
                }

                // 5. Batched in-between frames (all M-1 in one dispatch).
                let do_gen = mult > 1 && !(interpolate && stutter);
                if do_gen {
                    let mask_srv = if hud {
                        mask.current_srv()
                    } else {
                        mask.zero_srv()
                    };
                    let gen_mode = if interpolate {
                        GenMode::Interpolate
                    } else {
                        GenMode::Extrapolate
                    };
                    timer.begin_pass(ctx, "interp");
                    framegen.generate(
                        gfx,
                        gen_mode,
                        mult,
                        upscaler.output_srv(),
                        flow.flow_srv(),
                        flow.conf_srv(),
                        flow.prev_flow_srv(),
                        mask_srv,
                        flow.flow_size_f32(),
                        flow.flow_scale(),
                        a,
                        b,
                    )?;
                    timer.end_pass(ctx);
                }

                if do_gen && interpolate {
                    for k in 1..mult {
                        new_schedule[new_len] = StepKind::Gen(k);
                        new_len += 1;
                    }
                    new_schedule[new_len] = StepKind::Real;
                    new_len += 1;
                } else if do_gen {
                    // Extrapolation / Turbo Zero: show the real B immediately,
                    // then the predicted frames after it.
                    new_schedule[0] = StepKind::Real;
                    new_len = 1;
                    for k in 1..mult {
                        new_schedule[new_len] = StepKind::Gen(k);
                        new_len += 1;
                    }
                } else {
                    new_schedule[0] = StepKind::Real;
                    new_len = 1;
                }

                *cur_slice = b;
                self.flow_valid = true;
                self.pair_interval_ms = self.pacer.interval_ms;

                // Auto-calibration readback request (only when px/count auto).
                if self.eff.px_per_count <= 0.0 && self.flow_pairs % CALIB_INTERVAL == 1 {
                    unsafe {
                        ctx.CopyResource(&pipe.calib_staging, flow.flow_texture());
                    }
                    calibrate_now = true;
                }
            }
            pipe.schedule = new_schedule;
            *schedule_len = new_len;
            *schedule_pos = 0;
            *current_valid = false;
            let _ = (&frame, &sharpness);
            let _ = (src_w, src_h);

            // 6. Governor feedback once per real source frame.
            let gpu_ms = pipe.timer.total_ms();
            self.governor.update(gpu_ms, self.pacer.interval_ms)
        };

        self.apply_governor_action(action);
        self.last_seq = frame.seq;
        self.pair_b_qpc = frame.ts_qpc;
        self.last_calib_mouse = (frame.mouse_x, frame.mouse_y);
        if let Some(cap) = &self.capture {
            cap.mark_consumed(frame.seq);
        }
        if calibrate_now {
            self.sample_calibration(mouse_delta);
        }
        Ok(())
    }

    fn apply_governor_action(&mut self, action: GovernorAction) {
        match action {
            GovernorAction::LowerMultiplier(_) | GovernorAction::RestoreMultiplier(_) => {
                self.multiplier_override = Some(self.governor.multiplier);
                tracing::info!(
                    multiplier = self.governor.multiplier,
                    "governor adjusted multiplier"
                );
            }
            GovernorAction::LowerPreset(p) | GovernorAction::RestorePreset(p) => {
                self.preset_override = Some(p);
                tracing::info!(preset = p.name(), "governor adjusted preset");
            }
            GovernorAction::FlowToEighth | GovernorAction::FlowToQuarter => {
                tracing::debug!(
                    eighth = self.governor.flow_eighth,
                    "governor flow-resolution step (pipeline stays at init resolution)"
                );
            }
            GovernorAction::DisableBilateral
            | GovernorAction::EnableFastInterp
            | GovernorAction::DisableFastInterp
            | GovernorAction::None => {}
        }
    }

    /// Read the final flow grid from the staging texture (already copied) and
    /// feed the median vector + mouse delta into the rolling calibrator.
    fn sample_calibration(&mut self, mouse_delta: (i64, i64)) {
        let Some(pipe) = self.pipeline.as_ref() else {
            return;
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let ok = unsafe {
            self.gfx
                .context
                .Map(&pipe.calib_staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .is_ok()
        };
        if !ok {
            return;
        }
        const BIN_MIN: i32 = -256;
        const BINS: usize = 513;
        let mut hx = [0u32; BINS];
        let mut hy = [0u32; BINS];
        let mut count = 0u32;
        let stride_i16 = (mapped.RowPitch as usize) / 2;
        let base = mapped.pData as *const i16;
        for y in 0..pipe.calib_flow_h as usize {
            let row = unsafe {
                std::slice::from_raw_parts(base.add(y * stride_i16), pipe.calib_flow_w as usize * 2)
            };
            for pair in row.as_chunks::<2>().0 {
                let fx = (pair[0] as i32).clamp(BIN_MIN, BIN_MIN + BINS as i32 - 1);
                let fy = (pair[1] as i32).clamp(BIN_MIN, BIN_MIN + BINS as i32 - 1);
                hx[(fx - BIN_MIN) as usize] += 1;
                hy[(fy - BIN_MIN) as usize] += 1;
                count += 1;
            }
        }
        unsafe {
            self.gfx.context.Unmap(&pipe.calib_staging, 0);
        }
        if count == 0 {
            return;
        }
        let median = |hist: &[u32; BINS]| -> i32 {
            let half = count / 2;
            let mut acc = 0u32;
            for (i, &c) in hist.iter().enumerate() {
                acc += c;
                if acc > half {
                    return BIN_MIN + i as i32;
                }
            }
            BIN_MIN
        };
        // Flow values are integer L1 (quarter-resolution) pixels.
        let mx = median(&hx) as f32;
        let my = median(&hy) as f32;
        // Negate: content flow is opposite to camera mouse movement.
        let flow_px = [
            -(mx * FLOW_SRC_PX_PER_UNIT) as f64,
            -(my * FLOW_SRC_PX_PER_UNIT) as f64,
        ];
        let now_ms = qpc::now_ms();
        self.calibrator.note(
            now_ms,
            [mouse_delta.0 as f64, mouse_delta.1 as f64],
            flow_px,
        );
    }

    fn present_waiting(&mut self) -> Result<()> {
        let gfx = &self.gfx;
        let swap = &self.swap;
        unsafe {
            gfx.context
                .ClearRenderTargetView(swap.rtv(), &[0.01, 0.01, 0.015, 1.0]);
        }
        let mut msg = StackString::<96>::new();
        use std::fmt::Write as _;
        let _ = write!(
            msg,
            "WAITING FOR CAPTURE - PRESS CTRL+ALT+B OVER THE GAME WINDOW"
        );
        let w = swap.width;
        let h = swap.height;
        if let Some(pipe) = self.pipeline.as_mut() {
            pipe.overlay.begin(w, h);
            let scale = (w as f32 / 1920.0).clamp(0.75, 2.0) * 1.4;
            pipe.overlay.text(
                24.0 * scale,
                24.0 * scale,
                scale,
                [0.9, 0.95, 1.0, 1.0],
                msg.as_str(),
            );
            pipe.overlay.draw(gfx, swap.rtv())?;
        } else {
            // No pipeline yet: draw only text through a temporary path is not
            // possible, so present a cleared backbuffer.
        }
        let vsync = self.eff.vsync;
        self.swap.present(vsync)?;
        Ok(())
    }

    fn render_output(&mut self, now_qpc: i64) -> Result<bool> {
        let gfx = &self.gfx;
        let ctx = &gfx.context;
        let hud = self.eff.hud_protection;
        let warp_on = self.warp_enabled();
        let (px_per_count, calibrated) = self.px_per_count();
        let game_latency_ms = self.eff.game_latency_ms;
        let hfov_deg = self.eff.hfov_deg;
        let interpolate = self.eff.latency_mode == LatencyMode::Interpolate;
        let debug_mode = self.debug_mode;
        let stats_visible = self.stats_visible;
        let vsync = self.eff.vsync;

        let cursor = cursor_state();
        let (cursor_pos, cursor_showing) = match cursor {
            Some(c) => (
                [
                    (c.x - self.overlay_origin.0) as f32,
                    (c.y - self.overlay_origin.1) as f32,
                ],
                c.showing,
            ),
            None => ([0.0f32, 0.0], false),
        };

        // Resolve which step to show now: advance the per-pair schedule if it
        // has remaining steps, otherwise hold the current output frame and
        // re-warp it with fresh input.
        let (step, t_frac, is_gen) = {
            let pipe = self.pipeline.as_mut().unwrap();
            if pipe.schedule_pos < pipe.schedule_len {
                pipe.current = pipe.schedule[pipe.schedule_pos];
                pipe.schedule_pos += 1;
                pipe.current_valid = true;
            }
            let step = pipe.current;
            let (t_frac, is_gen) = match step {
                StepKind::Real => (0.0f32, false),
                StepKind::Gen(k) => (k as f32 / pipe.pair_m.max(1) as f32, true),
            };
            (step, t_frac, is_gen)
        };

        let freq = qpc::frequency() as f64;
        let interval_ticks = (self.pair_interval_ms as f64 * freq / 1000.0).max(1.0) as i64;
        let content_qpc = if !is_gen {
            self.pair_b_qpc
        } else if interpolate {
            self.pair_b_qpc - ((1.0 - t_frac) as f64 * interval_ticks as f64) as i64
        } else {
            self.pair_b_qpc + (t_frac as f64 * interval_ticks as f64) as i64
        };
        let latency_ticks = (game_latency_ms as f64 * freq / 1000.0) as i64;
        let latency_ms = (((now_qpc - content_qpc) as f64 * 1000.0 / freq).max(0.0)) as f32;

        // Late-warp: newest mouse input relative to the frame's content time.
        let mut shift_px = [0.0f32; 2];
        if warp_on && !cursor_showing && px_per_count > 0.0 {
            let target = (now_qpc - latency_ticks) as i64;
            let now_cum = self.input.cum_at(target);
            let frame_cum = self.input.cum_at((content_qpc - latency_ticks).max(0));
            let delta = (
                (now_cum.0 - frame_cum.0) as f32,
                (now_cum.1 - frame_cum.1) as f32,
            );
            let dst_w = self.swap.width as f32;
            let dst_h = self.swap.height as f32;
            let mut sx = -delta.0 * px_per_count;
            let mut sy = -delta.1 * px_per_count;
            if hfov_deg > 1.0 {
                let f = (dst_w * 0.5) / (hfov_deg.to_radians() * 0.5).tan();
                sx = -f * (sx / f).clamp(-1.2, 1.2).tan();
                sy = -f * (sy / f).clamp(-1.2, 1.2).tan();
            }
            // Large flick clamp: never shift more than 25% of the screen.
            sx = sx.clamp(-dst_w * 0.25, dst_w * 0.25);
            sy = sy.clamp(-dst_h * 0.25, dst_h * 0.25);
            shift_px = [sx, sy];
        }
        let shift_uv = [
            shift_px[0] / self.swap.width.max(1) as f32,
            shift_px[1] / self.swap.height.max(1) as f32,
        ];

        let flow_valid = self.flow_valid;
        let mask_valid = self.mask_valid && hud && flow_valid;

        let dst_w = self.swap.width;
        let dst_h = self.swap.height;
        let preset_now = self.current_preset();
        let multiplier_now = self.current_multiplier();
        let resolution_gain = 1.0 / (preset_now.scale() * preset_now.scale());

        {
            let pipe = self.pipeline.as_mut().unwrap();
            let Pipeline {
                timer,
                upscaler,
                framegen,
                flow,
                mask,
                warp,
                presenter,
                debug,
                overlay,
                cur_slice,
                ..
            } = pipe;
            let use_debug = debug_mode != DebugMode::Off && flow_valid;

            // Pick the source array + slice for this output frame.
            let (src_srv, slice): (&ID3D11ShaderResourceView, u32) = match step {
                StepKind::Real => (upscaler.output_srv(), *cur_slice),
                StepKind::Gen(k) => (framegen.output_srv(), k.saturating_sub(1)),
            };
            let mask_srv = if hud && mask_valid {
                mask.current_srv()
            } else {
                mask.zero_srv()
            };

            if use_debug {
                timer.begin_pass(ctx, "debug");
                debug.run(
                    gfx,
                    debug_mode,
                    flow.flow_srv(),
                    flow.conf_srv(),
                    mask_srv,
                    flow.flow_size_f32(),
                )?;
                timer.end_pass(ctx);
                timer.begin_pass(ctx, "present");
                presenter.draw(
                    gfx,
                    debug.output_srv(),
                    self.swap.rtv(),
                    dst_w,
                    dst_h,
                    dst_w,
                    dst_h,
                    [0.0, 0.0, 1.0, 1.0],
                    cursor_pos,
                    cursor_showing,
                )?;
                timer.end_pass(ctx);
            } else {
                timer.begin_pass(ctx, "warp");
                warp.run(gfx, src_srv, mask_srv, slice, shift_uv, mask_valid)?;
                timer.end_pass(ctx);
                timer.begin_pass(ctx, "present");
                presenter.draw(
                    gfx,
                    warp.output_srv(),
                    self.swap.rtv(),
                    dst_w,
                    dst_h,
                    dst_w,
                    dst_h,
                    [0.0, 0.0, 1.0, 1.0],
                    cursor_pos,
                    cursor_showing,
                )?;
                timer.end_pass(ctx);
            }

            if stats_visible {
                overlay.begin(dst_w, dst_h);
                let info = OverlayInfo {
                    mode: self.eff.latency_mode.name(),
                    preset: preset_now.name(),
                    multiplier: multiplier_now,
                    turbo: self.turbo_on,
                    bottleneck: self.governor.bottleneck.name(),
                    debug: debug_mode.name(),
                    governor_last: governor_action_name(self.governor.last_action),
                    px_per_count,
                    calibrated,
                    resolution_gain,
                    resolution_scale_pct: (preset_now.scale() * 100.0).round() as u32,
                };
                self.stats.total_multiplier = info.resolution_gain * multiplier_now as f32;
                self.stats.shift_px = shift_px;
                self.stats.draw(overlay, dst_w, dst_h, &info, timer);
                overlay.draw(gfx, self.swap.rtv())?;
            }

            timer.end_frame(ctx);
        }

        let gen_fps_note = is_gen;
        self.stats.note_present(now_qpc, latency_ms, gen_fps_note);
        self.swap.present(vsync)?;
        Ok(true)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.restore_game_window();
        if self.overlay_shown {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    self.overlay_hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
        self.capture = None;
        self.pipeline = None;
        let _ = &self.raw_mouse;
    }
}

fn governor_action_name(a: GovernorAction) -> &'static str {
    match a {
        GovernorAction::FlowToEighth => "flow->1/8",
        GovernorAction::DisableBilateral => "no-bilateral",
        GovernorAction::EnableFastInterp => "fast-interp",
        GovernorAction::LowerMultiplier(_) => "lower-mult",
        GovernorAction::LowerPreset(_) => "lower-preset",
        GovernorAction::RestorePreset(_) => "restore-preset",
        GovernorAction::RestoreMultiplier(_) => "restore-mult",
        GovernorAction::DisableFastInterp => "std-interp",
        GovernorAction::FlowToQuarter => "flow->1/4",
        GovernorAction::None => "ok",
    }
}

/// The overlay HWND must be excluded from capture and click-through. Applied
/// once after winit creates the window.
///
/// Windows only treats `WS_EX_TRANSPARENT` as click-through when the window is
/// also layered. We use `LWA_ALPHA = 255`, i.e. the window stays fully opaque
/// and displays the normal opaque flip-model swap chain -- this is only the
/// hit-testing opt-in, not alpha blending.
pub fn configure_overlay_window(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowLongPtrW,
        SetWindowPos, GWL_EXSTYLE, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    unsafe {
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let add = (WS_EX_LAYERED.0
            | WS_EX_TRANSPARENT.0
            | WS_EX_NOACTIVATE.0
            | WS_EX_TOOLWINDOW.0
            | WS_EX_TOPMOST.0) as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cur | add);
        if let Err(e) = SetLayeredWindowAttributes(
            hwnd,
            windows::Win32::Foundation::COLORREF(0),
            255,
            LWA_ALPHA,
        ) {
            tracing::warn!("SetLayeredWindowAttributes failed: {e:?}");
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOOWNERZORDER
                | SWP_NOACTIVATE
                | SWP_FRAMECHANGED,
        );
        if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
            tracing::debug!("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed: {e:?}");
        }
    }
}
