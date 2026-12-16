/// Frame pacer: tracks the real source interval and detects stutters.
pub struct Pacer {
    pub interval_ms: f32,
    pub initialized: bool,
    pub last_capture_ms: f64,
    pub stutter: bool,
    pub jitter_ms: f32,
    last_interval_ms: f32,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::new()
    }
}

impl Pacer {
    pub fn new() -> Self {
        Self {
            interval_ms: 16.6667,
            initialized: false,
            last_capture_ms: 0.0,
            stutter: false,
            jitter_ms: 0.0,
            last_interval_ms: 16.6667,
        }
    }

    /// Inform the pacer about a newly captured frame. Returns the estimated
    /// source interval in ms, or None on the first frame.
    pub fn note_capture(&mut self, capture_ms: f64) -> Option<f32> {
        if !self.initialized {
            self.initialized = true;
            self.last_capture_ms = capture_ms;
            return None;
        }
        let dt = (capture_ms - self.last_capture_ms).max(0.0) as f32;
        self.last_capture_ms = capture_ms;
        if dt <= 0.0 || dt > 500.0 {
            return None;
        }
        // Stutter: a gap larger than 2.5x the tracked interval. Do not
        // interpolate across it (the app repeats/uses the real frame).
        self.stutter = dt > self.interval_ms * 2.5;
        if !self.stutter {
            let prev = self.interval_ms;
            self.interval_ms = self.interval_ms * 0.9 + dt * 0.1;
            let diff = (dt - self.last_interval_ms).abs();
            self.jitter_ms = self.jitter_ms * 0.95 + diff * 0.05;
            self.last_interval_ms = dt;
            let _ = prev;
        }
        Some(dt)
    }

    /// Target presentation offset (ms after the real frame B arrived) for the
    /// k-th generated frame out of `m` total output frames.
    pub fn offset_ms(&self, k: u32, m: u32) -> f32 {
        if m == 0 {
            return 0.0;
        }
        self.interval_ms * (k as f32) / (m as f32)
    }

    /// When the GPU falls behind, drop generated frames first, never real ones.
    pub fn should_drop_generated(&self, frames_behind: u32) -> bool {
        frames_behind > 2
    }

    pub fn real_fps(&self) -> f32 {
        if self.interval_ms > 0.01 {
            1000.0 / self.interval_ms
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_tracks_frames_and_flags_stutter() {
        let mut p = Pacer::new();
        assert_eq!(p.note_capture(0.0), None);
        for i in 1..=20 {
            p.note_capture(i as f64 * 16.0);
        }
        assert!((p.interval_ms - 16.0).abs() < 0.5);
        assert!(!p.stutter);
        p.note_capture(20.0 * 16.0 + 80.0);
        assert!(p.stutter);
    }

    #[test]
    fn offsets_cover_the_source_interval() {
        let mut p = Pacer::new();
        p.interval_ms = 10.0;
        assert!((p.offset_ms(1, 4) - 2.5).abs() < 1e-4);
        assert!((p.offset_ms(3, 4) - 7.5).abs() < 1e-4);
    }
}
