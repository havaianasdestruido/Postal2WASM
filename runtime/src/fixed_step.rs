//! Fixed-rate simulation clock driven by animation-frame timestamps.

/// Work to perform before rendering the current frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FramePlan {
    pub steps: u32,
    pub step_seconds: f32,
    pub alpha: f32,
}

/// Limits catch-up work and discards excess elapsed time after long stalls.
#[derive(Debug, Clone)]
pub struct FixedClock {
    step: f64,
    max_steps: u32,
    previous_ms: Option<f64>,
    accumulator: f64,
}

impl FixedClock {
    /// Create a clock at 30 or 60 Hz, with bounded catch-up work.
    pub fn new(hz: u32, max_steps: u32) -> Self {
        assert!(matches!(hz, 30 | 60));
        assert!(max_steps > 0);
        Self {
            step: 1.0 / f64::from(hz),
            max_steps,
            previous_ms: None,
            accumulator: 0.0,
        }
    }

    /// Discard elapsed time on visibility changes or other discontinuities.
    pub fn reset(&mut self) {
        self.previous_ms = None;
        self.accumulator = 0.0;
    }

    pub fn advance(&mut self, now_ms: f64) -> FramePlan {
        let mut steps = 0;
        if !now_ms.is_finite() {
            self.reset();
        } else {
            if let Some(previous) = self.previous_ms {
                if now_ms < previous {
                    self.accumulator = 0.0;
                } else {
                    let elapsed = (now_ms - previous) * 0.001;
                    let limit = self.step * f64::from(self.max_steps);
                    self.accumulator += elapsed.min(limit);
                    // The epsilon accommodates timestamp rounding at tick boundaries.
                    steps = ((self.accumulator / self.step) + 1e-9).floor() as u32;
                    steps = steps.min(self.max_steps);
                    self.accumulator =
                        (self.accumulator - f64::from(steps) * self.step).clamp(0.0, self.step);
                }
            }
            self.previous_ms = Some(now_ms);
        }
        FramePlan {
            steps,
            step_seconds: self.step as f32,
            alpha: (self.accumulator / self.step) as f32,
        }
    }
}

/// Interpolate positions while keeping the current camera's immediate input.
pub fn interpolate_camera(
    previous: crate::renderer::camera::Camera,
    current: crate::renderer::camera::Camera,
    alpha: f32,
) -> crate::renderer::camera::Camera {
    let mut result = current;
    let t = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        0.0
    };
    for axis in 0..3 {
        result.position[axis] =
            previous.position[axis] + (current.position[axis] - previous.position[axis]) * t;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::camera::Camera;

    #[test]
    fn fixed_ticks_are_independent_of_render_rate() {
        for hz in [30, 60] {
            for render_hz in [30, 60, 120, 144] {
                let mut clock = FixedClock::new(hz, 8);
                assert_eq!(clock.advance(0.0).steps, 0);
                let mut ticks = 0;
                for frame in 1..=render_hz {
                    let plan = clock.advance(f64::from(frame) * 1000.0 / f64::from(render_hz));
                    ticks += plan.steps;
                    assert!((0.0..=1.0).contains(&plan.alpha));
                }
                assert_eq!(ticks, hz, "render rate {render_hz}");
            }
        }
    }

    #[test]
    fn stalls_resets_and_invalid_timestamps_are_bounded() {
        let mut clock = FixedClock::new(60, 4);
        clock.advance(0.0);
        assert_eq!(clock.advance(60_000.0).steps, 4);
        assert_eq!(clock.advance(60_000.0).steps, 0);
        assert_eq!(clock.advance(1.0).steps, 0);
        assert_eq!(clock.advance(f64::NAN).steps, 0);
        assert_eq!(clock.advance(1_000_000.0).steps, 0);
        clock.reset();
        assert_eq!(clock.advance(2_000_000.0).steps, 0);
    }

    #[test]
    fn interpolation_clamps_and_preserves_current_rotation() {
        let previous = Camera::default();
        let current = Camera::new([10.0, -4.0, 2.0], (1, 2, 3));
        assert_eq!(
            interpolate_camera(previous, current, 0.5).position,
            [5.0, -2.0, 1.0]
        );
        assert_eq!(interpolate_camera(previous, current, 2.0), current);
        assert_eq!(
            interpolate_camera(previous, current, f32::NAN).position,
            previous.position
        );
        assert_eq!(
            interpolate_camera(previous, current, 0.0).rotation,
            current.rotation
        );
    }
}
