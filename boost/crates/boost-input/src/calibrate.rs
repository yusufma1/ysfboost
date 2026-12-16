use std::collections::VecDeque;

struct Sample {
    t_ms: f64,
    counts: [f64; 2],
    px: [f64; 2],
}

/// Rolling regression between mouse deltas (raw counts) and the dominant /
/// median optical flow vector for the same frame pair. Produces
/// `px_per_count` in display/source pixels per count.
pub struct MouseCalibrator {
    window_ms: f64,
    samples: VecDeque<Sample>,
    estimate: f32,
    min_motion: f64,
}

impl Default for MouseCalibrator {
    fn default() -> Self {
        Self::new()
    }
}

impl MouseCalibrator {
    pub fn new() -> Self {
        Self {
            window_ms: 1000.0,
            samples: VecDeque::new(),
            estimate: 0.0,
            min_motion: 60.0,
        }
    }

    pub fn estimate(&self) -> Option<f32> {
        if self.estimate > 0.0 {
            Some(self.estimate)
        } else {
            None
        }
    }

    pub fn set_manual(&mut self, value: f32) {
        if value > 0.0 {
            self.estimate = value;
        }
    }

    pub fn reset(&mut self) {
        self.samples.clear();
        self.estimate = 0.0;
    }

    /// Feed one frame pair's mouse delta (counts) and dominant flow in source
    /// pixels (quarter-res flow * 4).
    pub fn note(&mut self, t_ms: f64, counts: [f64; 2], flow_px: [f64; 2]) {
        self.samples.push_back(Sample {
            t_ms,
            counts,
            px: flow_px,
        });
        while let Some(front) = self.samples.front() {
            if t_ms - front.t_ms > self.window_ms {
                self.samples.pop_front();
            } else {
                break;
            }
        }

        // Least squares through the origin, pooled over both axes.
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        let mut moved = 0.0f64;
        for s in &self.samples {
            num += s.counts[0] * s.px[0] + s.counts[1] * s.px[1];
            den += s.counts[0] * s.counts[0] + s.counts[1] * s.counts[1];
            moved += s.counts[0].abs() + s.counts[1].abs();
        }
        if den > self.min_motion * self.min_motion && moved > self.min_motion * 2.0 && num > 0.0 {
            let est = (num / den).clamp(0.0005, 2.0) as f32;
            self.estimate = est;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converges_to_ratio() {
        let mut c = MouseCalibrator::new();
        for i in 0..10 {
            c.note(i as f64 * 16.0, [10.0, -4.0], [0.5, -0.2]);
        }
        let est = c.estimate().expect("estimate");
        assert!((est - 0.05).abs() < 0.002, "est={est}");
    }

    #[test]
    fn ignores_tiny_motion() {
        let mut c = MouseCalibrator::new();
        c.note(0.0, [1.0, 0.0], [0.1, 0.0]);
        assert!(c.estimate().is_none());
    }
}
