//! Scrolling physics: release velocity, inertia and smoothed targets.
//!
//! Inertia follows `p(t) = p₀ + v₀·τ·(1 − e^(−t/τ))` and stops once the
//! speed falls under a threshold; wheel and keys move a target that the
//! position reaches by exponential smoothing. Edges stop the motion dead.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const TAU: f64 = 0.4;
/// Smoothing time constant of wheel and keyboard scrolling, in seconds.
pub const SMOOTHING: f64 = 0.070;
const VELOCITY_WINDOW: Duration = Duration::from_millis(100);

/// Speeds in logical pixels per second.
pub const FLING_MIN: f64 = 60.0;
pub const FLING_MAX: f64 = 8000.0;
pub const STOP_SPEED: f64 = 20.0;

/// Recent pointer positions, to measure the speed at release.
#[derive(Debug, Default, Clone)]
pub struct VelocityTracker {
    samples: VecDeque<(Instant, f64, f64)>,
}

impl VelocityTracker {
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn push(&mut self, at: Instant, x: f64, y: f64) {
        self.samples.push_back((at, x, y));
        while self.samples.len() > 2 && at.duration_since(self.samples[0].0) > VELOCITY_WINDOW {
            self.samples.pop_front();
        }
    }

    /// Slope between the first and last samples of the last 100 ms.
    pub fn velocity(&self, now: Instant) -> (f64, f64) {
        let recent: Vec<_> = self
            .samples
            .iter()
            .filter(|(t, ..)| now.duration_since(*t) <= VELOCITY_WINDOW)
            .collect();
        match (recent.first(), recent.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => {
                let dt = b.0.duration_since(a.0).as_secs_f64();
                ((b.1 - a.1) / dt, (b.2 - a.2) / dt)
            }
            _ => (0.0, 0.0),
        }
    }
}

/// A motion of a 2-D position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Motion {
    Still,
    Inertia {
        start: Instant,
        origin: (f64, f64),
        velocity: (f64, f64),
    },
    Smooth {
        target: (f64, f64),
        last: Instant,
    },
}

impl Motion {
    /// Starts inertia if the speed (physical px/s) is high enough; `scale`
    /// converts the logical thresholds to physical pixels.
    pub fn fling(now: Instant, position: (f64, f64), velocity: (f64, f64), scale: f64) -> Motion {
        let speed = velocity.0.hypot(velocity.1);
        if speed < FLING_MIN * scale {
            return Motion::Still;
        }
        let cap = (FLING_MAX * scale / speed).min(1.0);
        Motion::Inertia {
            start: now,
            origin: position,
            velocity: (velocity.0 * cap, velocity.1 * cap),
        }
    }

    pub fn is_moving(&self) -> bool {
        !matches!(self, Motion::Still)
    }

    /// Advances to `now`. Returns the new position; the motion becomes
    /// `Still` when it ends.
    pub fn step(&mut self, now: Instant, position: (f64, f64), scale: f64) -> (f64, f64) {
        match *self {
            Motion::Still => position,
            Motion::Inertia {
                start,
                origin,
                velocity,
            } => {
                let t = now.saturating_duration_since(start).as_secs_f64();
                let decay = (-t / TAU).exp();
                let moved = TAU * (1.0 - decay);
                if velocity.0.hypot(velocity.1) * decay < STOP_SPEED * scale {
                    *self = Motion::Still;
                }
                (origin.0 + velocity.0 * moved, origin.1 + velocity.1 * moved)
            }
            Motion::Smooth { target, last } => {
                let dt = now.saturating_duration_since(last).as_secs_f64();
                let keep = (-dt / SMOOTHING).exp();
                let next = (
                    target.0 + (position.0 - target.0) * keep,
                    target.1 + (position.1 - target.1) * keep,
                );
                if (next.0 - target.0).abs() < 0.5 && (next.1 - target.1).abs() < 0.5 {
                    *self = Motion::Still;
                    return target;
                }
                *self = Motion::Smooth { target, last: now };
                next
            }
        }
    }

    /// Where the motion is heading to: the smoothing target, or `position`.
    pub fn target(&self, position: (f64, f64)) -> (f64, f64) {
        match *self {
            Motion::Smooth { target, .. } => target,
            _ => position,
        }
    }

    /// Smooths the position toward `target`. The time already elapsed since
    /// the last frame of a running smoothing still counts.
    pub fn glide_to(&mut self, now: Instant, target: (f64, f64)) {
        let last = match *self {
            Motion::Smooth { last, .. } => last,
            _ => now,
        };
        *self = Motion::Smooth { target, last };
    }

    /// Moves the smoothing target by `delta`, starting from `position` if still.
    pub fn nudge(&mut self, now: Instant, position: (f64, f64), delta: (f64, f64)) {
        let base = self.target(position);
        self.glide_to(now, (base.0 + delta.0, base.1 + delta.1));
    }

    /// Stops the axes that met an edge at `position`; the other one goes on.
    pub fn stop_axes(&mut self, position: (f64, f64), stopped: (bool, bool)) {
        if let Motion::Inertia {
            origin, velocity, ..
        } = self
        {
            if stopped.0 {
                (origin.0, velocity.0) = (position.0, 0.0);
            }
            if stopped.1 {
                (origin.1, velocity.1) = (position.1, 0.0);
            }
            if *velocity == (0.0, 0.0) {
                *self = Motion::Still;
            }
        }
    }

    /// The content moved by `delta` under the motion (pages above were measured).
    pub fn shift(&mut self, delta: (f64, f64)) {
        let point = match self {
            Motion::Still => return,
            Motion::Inertia { origin, .. } => origin,
            Motion::Smooth { target, .. } => target,
        };
        *point = (point.0 + delta.0, point.1 + delta.1);
    }

    /// Keeps the target within bounds so that smoothing stops at the edges.
    pub fn clamp_target(&mut self, max: (f64, f64)) {
        if let Motion::Smooth { target, .. } = self {
            target.0 = target.0.clamp(0.0, max.0.max(0.0));
            target.1 = target.1.clamp(0.0, max.1.max(0.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inertia_travels_v0_tau_and_stops() {
        let t0 = Instant::now();
        let mut motion = Motion::fling(t0, (0.0, 0.0), (0.0, 1000.0), 1.0);
        assert!(motion.is_moving());
        let mut position = (0.0, 0.0);
        let mut t = t0;
        while motion.is_moving() {
            t += Duration::from_millis(16);
            position = motion.step(t, position, 1.0);
        }
        // Stops at 20 px/s: 1000·0.4·(1 − 20/1000) = 392.
        assert!((position.1 - 392.0).abs() < 2.0, "{position:?}");
        // The full distance tends to v₀·τ.
        let mut endless = Motion::Inertia {
            start: t0,
            origin: (0.0, 0.0),
            velocity: (0.0, 1000.0),
        };
        let far = endless.step(t0 + Duration::from_secs(10), (0.0, 0.0), 0.0);
        assert!((far.1 - 400.0).abs() < 0.01);
    }

    #[test]
    fn slow_releases_do_not_fling_and_fast_ones_are_capped() {
        let t0 = Instant::now();
        assert_eq!(
            Motion::fling(t0, (0.0, 0.0), (0.0, 50.0), 1.0),
            Motion::Still
        );
        match Motion::fling(t0, (0.0, 0.0), (0.0, 20000.0), 2.0) {
            Motion::Inertia { velocity, .. } => assert_eq!(velocity.1, 16000.0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn smoothing_converges_on_the_target() {
        let t0 = Instant::now();
        let mut motion = Motion::Still;
        motion.nudge(t0, (0.0, 0.0), (0.0, 120.0));
        motion.nudge(t0, (0.0, 0.0), (0.0, 120.0));
        let mut position = (0.0, 0.0);
        let mut t = t0;
        let mut steps = 0;
        while motion.is_moving() {
            t += Duration::from_millis(16);
            position = motion.step(t, position, 1.0);
            steps += 1;
        }
        assert_eq!(position, (0.0, 240.0));
        assert!(steps < 40, "{steps} frames");
    }

    #[test]
    fn velocity_uses_the_last_100_ms() {
        let t0 = Instant::now();
        let mut tracker = VelocityTracker::default();
        tracker.push(t0, 0.0, 0.0);
        tracker.push(t0 + Duration::from_millis(500), 0.0, 1000.0);
        tracker.push(t0 + Duration::from_millis(550), 0.0, 1050.0);
        tracker.push(t0 + Duration::from_millis(600), 0.0, 1100.0);
        let (_, vy) = tracker.velocity(t0 + Duration::from_millis(600));
        assert!((vy - 1000.0).abs() < 1.0, "{vy}");
    }
}
