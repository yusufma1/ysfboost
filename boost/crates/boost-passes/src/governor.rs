use crate::upscale::UpscalePreset;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bottleneck {
    Unknown,
    GpuBound,
    CpuBound,
}

impl Bottleneck {
    pub fn name(self) -> &'static str {
        match self {
            Bottleneck::Unknown => "unknown",
            Bottleneck::GpuBound => "GPU-bound",
            Bottleneck::CpuBound => "CPU-bound",
        }
    }
}

/// Return the per-source-frame GPU budget from the adapter name (steps/09).
pub fn budget_for_gpu(adapter_name: &str) -> f32 {
    let name = adapter_name.to_ascii_lowercase();
    if name.contains("1050") {
        6.0
    } else if name.contains("1060") {
        4.0
    } else if name.contains("1080") || name.contains("1070") || name.contains("1660") {
        2.5
    } else {
        4.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GovernorAction {
    FlowToEighth,
    DisableBilateral,
    EnableFastInterp,
    LowerMultiplier(u32),
    LowerPreset(UpscalePreset),
    RestorePreset(UpscalePreset),
    RestoreMultiplier(u32),
    DisableFastInterp,
    FlowToQuarter,
    None,
}

/// Dynamic quality governor. When over budget for 30 frames it sacrifices
/// quality in the fixed order from docs/02-max-performance.md; when well under
/// budget for 120 frames it slowly recovers upward. Never touches latency mode.
pub struct Governor {
    pub budget_ms: f32,
    pub max_multiplier: u32,
    pub preset: UpscalePreset,
    pub multiplier: u32,
    pub flow_eighth: bool,
    pub bilateral: bool,
    pub fast_interp: bool,
    over_frames: u32,
    under_frames: u32,
    pub bottleneck: Bottleneck,
    pub gpu_ms_ewma: f32,
    pub last_action: GovernorAction,
}

impl Governor {
    pub fn new(
        budget_ms: f32,
        preset: UpscalePreset,
        multiplier: u32,
        max_multiplier: u32,
    ) -> Self {
        Self {
            budget_ms,
            max_multiplier: max_multiplier.clamp(1, 8),
            preset,
            multiplier: multiplier.clamp(1, 8),
            flow_eighth: false,
            bilateral: false,
            fast_interp: false,
            over_frames: 0,
            under_frames: 0,
            bottleneck: Bottleneck::Unknown,
            gpu_ms_ewma: 0.0,
            last_action: GovernorAction::None,
        }
    }

    /// Feed one frame's measured GPU ms and the real source interval (ms).
    pub fn update(&mut self, gpu_ms: f32, source_interval_ms: f32) -> GovernorAction {
        // Bottleneck detector: GPU-bound if Boost's GPU work fills most of the
        // source interval, CPU-bound if the game is paced by CPU submission.
        if source_interval_ms > 0.05 {
            let gpu_ratio = gpu_ms / source_interval_ms;
            self.bottleneck = if gpu_ratio > 0.7 {
                Bottleneck::GpuBound
            } else {
                Bottleneck::CpuBound
            };
        }
        if self.gpu_ms_ewma <= 0.0 {
            self.gpu_ms_ewma = gpu_ms;
        } else {
            self.gpu_ms_ewma = self.gpu_ms_ewma * 0.95 + gpu_ms * 0.05;
        }

        // Consecutive-frame counters already reject isolated spikes, so gate
        // on the current sample rather than adding EWMA recovery lag.
        if gpu_ms > self.budget_ms {
            self.over_frames += 1;
            self.under_frames = 0;
            if self.over_frames >= 30 {
                self.over_frames = 0;
                let action = self.step_down();
                self.last_action = action;
                return action;
            }
        } else if gpu_ms < self.budget_ms * 0.6 {
            self.under_frames += 1;
            self.over_frames = 0;
            if self.under_frames >= 120 {
                self.under_frames = 0;
                let action = self.step_up();
                self.last_action = action;
                return action;
            }
        } else {
            self.over_frames = 0;
            self.under_frames = 0;
        }
        GovernorAction::None
    }

    fn step_down(&mut self) -> GovernorAction {
        // 1. Flow to 1/8 resolution.
        if !self.flow_eighth {
            self.flow_eighth = true;
            return GovernorAction::FlowToEighth;
        }
        // 2. Drop bilateral flow upsampling (if it was ever enabled).
        if self.bilateral {
            self.bilateral = false;
            return GovernorAction::DisableBilateral;
        }
        // 3. Interp fast path everywhere.
        if !self.fast_interp {
            self.fast_interp = true;
            return GovernorAction::EnableFastInterp;
        }
        // 4. Lower multiplier by one.
        if self.multiplier > 1 {
            self.multiplier -= 1;
            return GovernorAction::LowerMultiplier(self.multiplier);
        }
        // 5. Lower resolution preset one tier.
        let lower = self.preset.lower();
        if lower != self.preset {
            self.preset = lower;
            return GovernorAction::LowerPreset(self.preset);
        }
        GovernorAction::None
    }

    fn step_up(&mut self) -> GovernorAction {
        // Recover in reverse order, one tier at a time.
        let target = match self.preset {
            UpscalePreset::Quality => UpscalePreset::Quality,
            _ => self.preset.higher(),
        };
        if self.fast_interp {
            // Only start restoring after the cheapest quality items are back.
        }
        if self.flow_eighth {
            self.flow_eighth = false;
            return GovernorAction::FlowToQuarter;
        }
        if self.fast_interp {
            self.fast_interp = false;
            return GovernorAction::DisableFastInterp;
        }
        if self.multiplier < self.max_multiplier {
            self.multiplier += 1;
            return GovernorAction::RestoreMultiplier(self.multiplier);
        }
        if target != self.preset {
            self.preset = target;
            return GovernorAction::RestorePreset(self.preset);
        }
        if !self.bilateral {
            self.bilateral = true;
            return GovernorAction::None;
        }
        GovernorAction::None
    }
}

/// Pick the frame-gen multiplier that targets the display refresh rate.
pub fn pick_multiplier_for_refresh(refresh_hz: f32, real_fps: f32, max_multiplier: u32) -> u32 {
    if real_fps <= 0.5 {
        return max_multiplier.clamp(1, 8);
    }
    let needed = (refresh_hz / real_fps).ceil() as u32;
    needed.clamp(1, max_multiplier.clamp(1, 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn governor_steps_down_in_order_and_recovers() {
        let mut g = Governor::new(4.0, UpscalePreset::Balanced, 4, 8);
        let mut actions = Vec::new();
        for _ in 0..30 {
            actions.push(g.update(6.0, 16.0));
        }
        assert_eq!(actions[29], GovernorAction::FlowToEighth);
        for _ in 0..30 {
            g.update(6.0, 16.0);
        }
        assert!(g.flow_eighth);
        assert!(g.fast_interp);
        assert!(g.multiplier <= 4);
        for _ in 0..120 {
            g.update(1.0, 16.0);
        }
        assert!(!g.flow_eighth);
    }

    #[test]
    fn budget_heuristics() {
        assert_eq!(budget_for_gpu("NVIDIA GeForce GTX 1050"), 6.0);
        assert_eq!(budget_for_gpu("NVIDIA GeForce GTX 1060 6GB"), 4.0);
        assert_eq!(budget_for_gpu("NVIDIA GeForce GTX 1080 Ti"), 2.5);
        assert_eq!(budget_for_gpu("Radeon RX 580"), 4.0);
    }

    #[test]
    fn multiplier_targets_refresh() {
        assert_eq!(pick_multiplier_for_refresh(144.0, 40.0, 8), 4);
        assert_eq!(pick_multiplier_for_refresh(60.0, 30.0, 8), 2);
        assert_eq!(pick_multiplier_for_refresh(240.0, 20.0, 8), 8);
    }
}
