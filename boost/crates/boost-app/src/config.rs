//! `config.toml` schema (steps/11 + docs/02 + docs/03), per-game profiles
//! and hot-reload watching.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use boost_passes::upscale::UpscalePreset;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub upscale: UpscaleConfig,
    pub framegen: FramegenConfig,
    pub latency: LatencyConfig,
    pub turbo: TurboConfig,
    pub display: DisplayConfig,
    pub profiles: HashMap<String, ProfileOverrides>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub start_minimized: bool,
    pub target_window_title: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UpscaleConfig {
    pub enabled: bool,
    pub preset: String,
    pub sharpness: f32,
}

impl Default for UpscaleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            preset: "balanced".to_string(),
            sharpness: 0.4,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FramegenConfig {
    pub multiplier: u32,
    pub quality: String,
    pub hud_protection: bool,
}

impl Default for FramegenConfig {
    fn default() -> Self {
        Self {
            multiplier: 2,
            quality: "auto".to_string(),
            hud_protection: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LatencyConfig {
    pub mode: String,
    pub late_warp: bool,
    pub game_latency_ms: f32,
    pub px_per_count: f32,
    pub hfov_deg: f32,
}

impl Default for LatencyConfig {
    fn default() -> Self {
        Self {
            mode: "zero".to_string(),
            late_warp: true,
            game_latency_ms: 25.0,
            px_per_count: 0.0,
            hfov_deg: 0.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TurboConfig {
    pub enabled: bool,
    pub latency_mode: String,
    pub use_hook: bool,
    pub resolution_scale: f32,
    pub framegen_multiplier: u32,
    pub flow_resolution: String,
    pub auto_resize_game_window: bool,
    pub auto_cap_to_refresh: bool,
}

impl Default for TurboConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            latency_mode: "zero".to_string(),
            use_hook: false,
            resolution_scale: 0.50,
            framegen_multiplier: 4,
            flow_resolution: "eighth".to_string(),
            auto_resize_game_window: true,
            auto_cap_to_refresh: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayConfig {
    pub vsync: bool,
    pub tearing: bool,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            vsync: false,
            tearing: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileOverrides {
    pub general: Option<GeneralOverride>,
    pub upscale: Option<UpscaleOverride>,
    pub framegen: Option<FramegenOverride>,
    pub latency: Option<LatencyOverride>,
    pub turbo: Option<TurboOverride>,
    pub display: Option<DisplayOverride>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralOverride {
    pub start_minimized: Option<bool>,
    pub target_window_title: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpscaleOverride {
    pub enabled: Option<bool>,
    pub preset: Option<String>,
    pub sharpness: Option<f32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FramegenOverride {
    pub multiplier: Option<u32>,
    pub quality: Option<String>,
    pub hud_protection: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LatencyOverride {
    pub mode: Option<String>,
    pub late_warp: Option<bool>,
    pub game_latency_ms: Option<f32>,
    pub px_per_count: Option<f32>,
    pub hfov_deg: Option<f32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TurboOverride {
    pub enabled: Option<bool>,
    pub latency_mode: Option<String>,
    pub use_hook: Option<bool>,
    pub resolution_scale: Option<f32>,
    pub framegen_multiplier: Option<u32>,
    pub flow_resolution: Option<String>,
    pub auto_resize_game_window: Option<bool>,
    pub auto_cap_to_refresh: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayOverride {
    pub vsync: Option<bool>,
    pub tearing: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencyMode {
    Zero,
    Extrapolate,
    Interpolate,
}

impl LatencyMode {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "interpolate" => LatencyMode::Interpolate,
            "extrapolate" => LatencyMode::Extrapolate,
            _ => LatencyMode::Zero,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LatencyMode::Zero => "zero",
            LatencyMode::Extrapolate => "extrapolate",
            LatencyMode::Interpolate => "interpolate",
        }
    }
}

/// Effective settings after merging `[profiles."game.exe"]` over the base config.
#[derive(Clone, Debug)]
pub struct EffectiveConfig {
    pub start_minimized: bool,
    pub target_window_title: String,
    pub upscale_enabled: bool,
    pub preset: UpscalePreset,
    pub sharpness: f32,
    pub multiplier: u32,
    pub framegen_quality: String,
    pub hud_protection: bool,
    pub latency_mode: LatencyMode,
    pub late_warp: bool,
    pub game_latency_ms: f32,
    pub px_per_count: f32,
    pub hfov_deg: f32,
    pub turbo_enabled: bool,
    pub turbo_use_hook: bool,
    pub resolution_scale: f32,
    pub turbo_framegen_multiplier: u32,
    pub flow_resolution: String,
    pub auto_resize_game_window: bool,
    pub auto_cap_to_refresh: bool,
    pub vsync: bool,
    pub tearing: bool,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))?;
        Ok(cfg)
    }

    /// Pick the profile matching a process basename (case-insensitive).
    pub fn effective(&self, process_name: Option<&str>) -> EffectiveConfig {
        self.effective_with_turbo(process_name, None)
    }

    /// Like [`Config::effective`] but lets the runtime override the Turbo
    /// on/off state (Ctrl+Alt+T hotkey).
    pub fn effective_with_turbo(
        &self,
        process_name: Option<&str>,
        turbo_override: Option<bool>,
    ) -> EffectiveConfig {
        let mut eff = EffectiveConfig {
            start_minimized: self.general.start_minimized,
            target_window_title: self.general.target_window_title.clone(),
            upscale_enabled: self.upscale.enabled,
            preset: UpscalePreset::from_str(&self.upscale.preset),
            sharpness: self.upscale.sharpness.clamp(0.0, 1.0),
            multiplier: self.framegen.multiplier.clamp(1, 8),
            framegen_quality: self.framegen.quality.clone(),
            hud_protection: self.framegen.hud_protection,
            latency_mode: LatencyMode::parse(&self.latency.mode),
            late_warp: self.latency.late_warp,
            game_latency_ms: self.latency.game_latency_ms.max(0.0),
            px_per_count: self.latency.px_per_count.max(0.0),
            hfov_deg: self.latency.hfov_deg.max(0.0),
            turbo_enabled: turbo_override.unwrap_or(self.turbo.enabled),
            turbo_use_hook: self.turbo.use_hook,
            resolution_scale: self.turbo.resolution_scale.clamp(0.25, 1.0),
            turbo_framegen_multiplier: self.turbo.framegen_multiplier.clamp(1, 8),
            flow_resolution: self.turbo.flow_resolution.clone(),
            auto_resize_game_window: self.turbo.auto_resize_game_window,
            auto_cap_to_refresh: self.turbo.auto_cap_to_refresh,
            vsync: self.display.vsync,
            tearing: self.display.tearing,
        };
        if let Some(name) = process_name {
            if let Some(p) = self.profile_for(name) {
                if let Some(g) = &p.general {
                    if let Some(v) = g.start_minimized {
                        eff.start_minimized = v;
                    }
                    if let Some(v) = &g.target_window_title {
                        eff.target_window_title = v.clone();
                    }
                }
                if let Some(u) = &p.upscale {
                    if let Some(v) = u.enabled {
                        eff.upscale_enabled = v;
                    }
                    if let Some(v) = &u.preset {
                        eff.preset = UpscalePreset::from_str(v);
                    }
                    if let Some(v) = u.sharpness {
                        eff.sharpness = v.clamp(0.0, 1.0);
                    }
                }
                if let Some(f) = &p.framegen {
                    if let Some(v) = f.multiplier {
                        eff.multiplier = v.clamp(1, 8);
                    }
                    if let Some(v) = &f.quality {
                        eff.framegen_quality = v.clone();
                    }
                    if let Some(v) = f.hud_protection {
                        eff.hud_protection = v;
                    }
                }
                if let Some(l) = &p.latency {
                    if let Some(v) = &l.mode {
                        eff.latency_mode = LatencyMode::parse(v);
                    }
                    if let Some(v) = l.late_warp {
                        eff.late_warp = v;
                    }
                    if let Some(v) = l.game_latency_ms {
                        eff.game_latency_ms = v.max(0.0);
                    }
                    if let Some(v) = l.px_per_count {
                        eff.px_per_count = v.max(0.0);
                    }
                    if let Some(v) = l.hfov_deg {
                        eff.hfov_deg = v.max(0.0);
                    }
                }
                if let Some(t) = &p.turbo {
                    if let Some(v) = t.enabled {
                        if turbo_override.is_none() {
                            eff.turbo_enabled = v;
                        }
                    }
                    if let Some(v) = &t.latency_mode {
                        eff.latency_mode = LatencyMode::parse(v);
                    }
                    if let Some(v) = t.use_hook {
                        eff.turbo_use_hook = v;
                    }
                    if let Some(v) = t.resolution_scale {
                        eff.resolution_scale = v.clamp(0.25, 1.0);
                    }
                    if let Some(v) = t.framegen_multiplier {
                        eff.turbo_framegen_multiplier = v.clamp(1, 8);
                    }
                    if let Some(v) = &t.flow_resolution {
                        eff.flow_resolution = v.clone();
                    }
                    if let Some(v) = t.auto_resize_game_window {
                        eff.auto_resize_game_window = v;
                    }
                    if let Some(v) = t.auto_cap_to_refresh {
                        eff.auto_cap_to_refresh = v;
                    }
                }
                if let Some(d) = &p.display {
                    if let Some(v) = d.vsync {
                        eff.vsync = v;
                    }
                    if let Some(v) = d.tearing {
                        eff.tearing = v;
                    }
                }
            }
        }
        if eff.turbo_enabled {
            // Turbo preset: low render scale (auto-resized game window) stacked
            // with the Turbo frame-gen multiplier and flow resolution.
            eff.preset = if eff.resolution_scale <= 0.41 {
                UpscalePreset::TurboExtreme
            } else {
                UpscalePreset::Turbo
            };
            eff.multiplier = eff.turbo_framegen_multiplier;
            if eff.latency_mode == LatencyMode::Interpolate {
                // Turbo never trades latency for speed (docs/03): zero mode is
                // extrapolation; interpolation stays opt-in for non-Turbo.
                eff.latency_mode = LatencyMode::Zero;
            }
        }
        eff
    }

    fn profile_for(&self, process_name: &str) -> Option<&ProfileOverrides> {
        let lower = process_name.to_ascii_lowercase();
        for (key, value) in &self.profiles {
            if key.eq_ignore_ascii_case(process_name) || key.eq_ignore_ascii_case(&lower) {
                return Some(value);
            }
        }
        // Allow profiles keyed by full path too.
        for (key, value) in &self.profiles {
            let key_lower = key.to_ascii_lowercase();
            if key_lower.ends_with(&lower) {
                return Some(value);
            }
        }
        None
    }
}

/// Cheap file-change watcher (mtime) for hot reload.
pub struct ConfigWatcher {
    path: PathBuf,
    last_mtime: Option<SystemTime>,
    last_check: f64,
}

impl ConfigWatcher {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let last_mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
        Self {
            path,
            last_mtime,
            last_check: 0.0,
        }
    }

    /// Returns the new `Config` when the file has changed and parses cleanly.
    pub fn poll(&mut self, now_ms: f64) -> Option<Config> {
        if now_ms - self.last_check < 250.0 {
            return None;
        }
        self.last_check = now_ms;
        let mtime = fs::metadata(&self.path).and_then(|m| m.modified()).ok()?;
        if self.last_mtime == Some(mtime) {
            return None;
        }
        match Config::load(&self.path) {
            Ok(cfg) => {
                self.last_mtime = Some(mtime);
                Some(cfg)
            }
            Err(e) => {
                tracing::warn!("config hot reload failed, keeping previous config: {e:?}");
                self.last_mtime = Some(mtime);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_step_11() {
        let c = Config::default();
        let e = c.effective(None);
        assert!(e.upscale_enabled);
        assert_eq!(e.preset, UpscalePreset::Balanced);
        assert_eq!(e.multiplier, 2);
        assert!(e.hud_protection);
        assert!(e.late_warp);
        assert_eq!(e.game_latency_ms, 25.0);
        assert!(!e.turbo_enabled);
        assert!(!e.vsync && e.tearing);
    }

    #[test]
    fn shipped_config_parses() {
        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../config.toml"));
        let c = Config::load(path).expect("repository config.toml must parse");
        let e = c.effective(Some("example.exe"));
        assert_eq!(e.preset, UpscalePreset::Performance);
        assert_eq!(e.multiplier, 3);
        let base = c.effective(Some("other.exe"));
        assert_eq!(base.preset, UpscalePreset::Balanced);
        assert_eq!(base.multiplier, 2);
    }

    #[test]
    fn profile_overrides_and_turbo() {
        let text = r#"
[upscale]
preset = "balanced"
[framegen]
multiplier = 2
[turbo]
enabled = false
resolution_scale = 0.50
framegen_multiplier = 4
[profiles."game.exe"]
upscale.preset = "performance"
framegen.multiplier = 3
"#;
        let c: Config = toml::from_str(text).unwrap();
        let e = c.effective(Some("GAME.EXE"));
        assert_eq!(e.preset, UpscalePreset::Performance);
        assert_eq!(e.multiplier, 3);
        let e2 = c.effective(Some("other.exe"));
        assert_eq!(e2.preset, UpscalePreset::Balanced);
        assert_eq!(e2.multiplier, 2);

        let text2 = r#"
[turbo]
enabled = true
resolution_scale = 0.50
framegen_multiplier = 4
[latency]
mode = "interpolate"
"#;
        let c2: Config = toml::from_str(text2).unwrap();
        let e3 = c2.effective(None);
        assert!(e3.turbo_enabled);
        assert_eq!(e3.preset, UpscalePreset::Turbo);
        assert_eq!(e3.multiplier, 4);
        assert_eq!(e3.latency_mode, LatencyMode::Zero);
    }
}
