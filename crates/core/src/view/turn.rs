//! Page turning: a state machine fed by drags, taps and keys, and the
//! geometry of the paper curl, made only of rectangles and gradients.

use crate::settings::PageTransition;
use std::time::{Duration, Instant};

const CURL_DURATION: Duration = Duration::from_millis(420);
const SLIDE_DURATION: Duration = Duration::from_millis(240);
const MIN_DURATION: Duration = Duration::from_millis(100);
/// Fraction of the width past which a released drag turns the page.
pub const COMMIT_PROGRESS: f64 = 0.33;
/// Release speed (logical px/s, in the turning direction) that turns the page.
pub const COMMIT_SPEED: f64 = 600.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnDir {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Idle,
    Dragging {
        dir: TurnDir,
        progress: f64,
    },
    Animating {
        dir: TurnDir,
        from: f64,
        to: f64,
        start: Instant,
        duration: Duration,
        full: bool,
    },
}

/// The end of a turn: `committed` tells whether the page changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completed {
    pub dir: TurnDir,
    pub committed: bool,
}

/// A turn in progress: `progress` goes from 0 (not started) to 1 (turned).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnVisual {
    pub dir: TurnDir,
    pub progress: f64,
}

impl TurnVisual {
    /// How folded the top page is: 0 flat, 1 fully turned over.
    pub fn fold(&self) -> f64 {
        match self.dir {
            TurnDir::Forward => self.progress,
            TurnDir::Backward => 1.0 - self.progress,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TurnMachine {
    state: State,
    pub style: PageTransition,
}

fn ease_in_out_cubic(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

impl TurnMachine {
    pub fn new(style: PageTransition) -> Self {
        TurnMachine {
            state: State::Idle,
            style,
        }
    }

    pub fn is_idle(&self) -> bool {
        self.state == State::Idle
    }

    pub fn is_animating(&self) -> bool {
        matches!(self.state, State::Animating { .. })
    }

    fn full_duration(&self) -> Duration {
        match self.style {
            PageTransition::Curl => CURL_DURATION,
            PageTransition::Slide => SLIDE_DURATION,
            PageTransition::None => Duration::ZERO,
        }
    }

    /// Starts a whole turn (tap, key, wheel). With no animation the turn
    /// completes at once and is returned.
    pub fn start(&mut self, now: Instant, dir: TurnDir) -> Option<Completed> {
        if self.style == PageTransition::None {
            self.state = State::Idle;
            return Some(Completed {
                dir,
                committed: true,
            });
        }
        self.state = State::Animating {
            dir,
            from: 0.0,
            to: 1.0,
            start: now,
            duration: self.full_duration(),
            full: true,
        };
        None
    }

    /// Follows the finger: `progress` is the horizontal distance over the width.
    pub fn drag(&mut self, dir: TurnDir, progress: f64) {
        self.state = State::Dragging {
            dir,
            progress: progress.clamp(0.0, 1.0),
        };
    }

    /// Ends a drag; `speed` is the release speed in the turning direction
    /// (logical px/s). Returns the completion if there is no animation.
    pub fn release(&mut self, now: Instant, speed: f64) -> Option<Completed> {
        let State::Dragging { dir, progress } = self.state else {
            return None;
        };
        let commit = progress >= COMMIT_PROGRESS || speed > COMMIT_SPEED;
        let to = if commit { 1.0 } else { 0.0 };
        if self.style == PageTransition::None {
            self.state = State::Idle;
            return Some(Completed {
                dir,
                committed: commit,
            });
        }
        let remaining = (to - progress).abs();
        let duration = self.full_duration().mul_f64(remaining).max(MIN_DURATION);
        self.state = State::Animating {
            dir,
            from: progress,
            to,
            start: now,
            duration,
            full: false,
        };
        None
    }

    /// Drops a drag without animation (for example when a pinch starts).
    pub fn cancel(&mut self) {
        if matches!(self.state, State::Dragging { .. }) {
            self.state = State::Idle;
        }
    }

    /// Ends the running animation at once.
    pub fn finish_now(&mut self) -> Option<Completed> {
        match self.state {
            State::Animating { dir, to, .. } => {
                self.state = State::Idle;
                Some(Completed {
                    dir,
                    committed: to >= 1.0,
                })
            }
            _ => None,
        }
    }

    /// Advances the animation; returns its completion when it ends.
    pub fn step(&mut self, now: Instant) -> Option<Completed> {
        match self.state {
            State::Animating {
                start, duration, ..
            } if now >= start + duration => self.finish_now(),
            _ => None,
        }
    }

    pub fn visual(&self, now: Instant) -> Option<TurnVisual> {
        match self.state {
            State::Idle => None,
            State::Dragging { dir, progress } => Some(TurnVisual { dir, progress }),
            State::Animating {
                dir,
                from,
                to,
                start,
                duration,
                full,
            } => {
                let t = if duration.is_zero() {
                    1.0
                } else {
                    (now.saturating_duration_since(start).as_secs_f64() / duration.as_secs_f64())
                        .min(1.0)
                };
                let eased = if full && self.style == PageTransition::Curl {
                    ease_in_out_cubic(t)
                } else {
                    ease_out_cubic(t)
                };
                Some(TurnVisual {
                    dir,
                    progress: from + (to - from) * eased,
                })
            }
        }
    }
}

/// A horizontal span `[x, x + width)` in viewport pixels, with the opacity of
/// its shadow where it has one.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Span {
    pub x: f64,
    pub width: f64,
    pub alpha: f64,
}

/// Geometry of the curl in the rectangle of the top page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurlGeometry {
    /// Part of the top page still flat.
    pub flat: Span,
    /// Shadow cast on the page underneath, darkest at the crease.
    pub under_shadow: Span,
    /// The folded flap, showing the back of the page.
    pub flap: Span,
    /// Shadow of the flap on the top page, darkest against the flap.
    pub flap_shadow: Span,
}

/// Curl of a page of width `width` at `page_x`, folded by `fold` (0 to 1).
/// `u` runs from the binding (0) to the free edge (`width`); the binding is
/// on the left in left-to-right reading, on the right otherwise. `scale`
/// converts the logical caps of the shadow widths into physical pixels.
pub fn curl(page_x: f64, width: f64, fold: f64, rtl: bool, scale: f64) -> CurlGeometry {
    let fold = fold.clamp(0.0, 1.0);
    let crease = width * (1.0 - fold);
    let flap = width - crease;
    let k = 4.0 * fold * (1.0 - fold);
    let s1 = (0.10 * width).min(48.0 * scale);
    let s2 = (0.06 * width).min(28.0 * scale);
    let span = |u0: f64, u1: f64, alpha: f64| {
        let w = (u1 - u0).max(0.0);
        let x = if rtl {
            page_x + width - u1
        } else {
            page_x + u0
        };
        Span { x, width: w, alpha }
    };
    CurlGeometry {
        flat: span(0.0, crease, 0.0),
        under_shadow: span(crease, crease + s1, 0.30 * k),
        flap: span(crease - flap, crease, 0.0),
        flap_shadow: span(crease - flap - s2, crease - flap, 0.22 * k),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn released_drags_commit_or_cancel() {
        let t0 = Instant::now();
        let mut m = TurnMachine::new(PageTransition::Curl);
        m.drag(TurnDir::Forward, 0.4);
        assert!(m.release(t0, 0.0).is_none());
        assert_eq!(
            m.step(t0 + ms(1000)),
            Some(Completed {
                dir: TurnDir::Forward,
                committed: true
            })
        );

        m.drag(TurnDir::Backward, 0.2);
        m.release(t0, 100.0);
        assert_eq!(
            m.step(t0 + ms(1000)),
            Some(Completed {
                dir: TurnDir::Backward,
                committed: false
            })
        );

        m.drag(TurnDir::Forward, 0.1);
        m.release(t0, 700.0);
        assert_eq!(m.step(t0 + ms(1000)).map(|c| c.committed), Some(true));
    }

    #[test]
    fn durations_follow_the_remaining_path() {
        let t0 = Instant::now();
        let mut m = TurnMachine::new(PageTransition::Curl);
        m.drag(TurnDir::Forward, 0.9);
        m.release(t0, 0.0);
        // 10 % of 420 ms is under the 100 ms minimum.
        assert!(m.step(t0 + ms(99)).is_none());
        assert!(m.step(t0 + ms(100)).is_some());

        let mut m = TurnMachine::new(PageTransition::Slide);
        m.start(t0, TurnDir::Forward);
        assert!(m.step(t0 + ms(239)).is_none());
        let mid = m.visual(t0 + ms(120)).unwrap();
        assert!(mid.progress > 0.5 && mid.progress < 1.0);
        assert!(m.step(t0 + ms(240)).is_some());
    }

    #[test]
    fn no_animation_turns_at_once_and_chaining_finishes_first() {
        let t0 = Instant::now();
        let mut m = TurnMachine::new(PageTransition::None);
        assert_eq!(
            m.start(t0, TurnDir::Backward),
            Some(Completed {
                dir: TurnDir::Backward,
                committed: true
            })
        );
        let mut m = TurnMachine::new(PageTransition::Curl);
        m.start(t0, TurnDir::Forward);
        assert_eq!(
            m.finish_now(),
            Some(Completed {
                dir: TurnDir::Forward,
                committed: true
            })
        );
        assert!(m.is_idle());
    }

    #[test]
    fn fold_runs_backwards_for_previous_pages() {
        let v = TurnVisual {
            dir: TurnDir::Backward,
            progress: 0.25,
        };
        assert_eq!(v.fold(), 0.75);
        assert_eq!(
            TurnVisual {
                dir: TurnDir::Forward,
                progress: 0.25
            }
            .fold(),
            0.25
        );
    }

    #[test]
    fn curl_geometry_and_its_mirror() {
        let g = curl(100.0, 400.0, 0.5, false, 1.0);
        assert_eq!(
            g.flat,
            Span {
                x: 100.0,
                width: 200.0,
                alpha: 0.0
            }
        );
        assert_eq!(
            g.flap,
            Span {
                x: 100.0,
                width: 200.0,
                alpha: 0.0
            }
        );
        assert_eq!(g.under_shadow.x, 300.0);
        assert_eq!(g.under_shadow.width, 40.0);
        assert!((g.under_shadow.alpha - 0.30).abs() < 1e-9);
        assert!((g.flap_shadow.alpha - 0.22).abs() < 1e-9);
        assert_eq!(g.flap_shadow.width, 24.0);

        let m = curl(100.0, 400.0, 0.5, true, 1.0);
        assert_eq!(m.flat.x, 300.0);
        assert_eq!(m.under_shadow.x, 100.0 + 400.0 - 240.0);
        // Flat at the start, gone at the end, shadows fade at both ends.
        assert_eq!(curl(0.0, 400.0, 0.0, false, 1.0).flat.width, 400.0);
        assert_eq!(curl(0.0, 400.0, 1.0, false, 1.0).flat.width, 0.0);
        assert_eq!(curl(0.0, 400.0, 1.0, false, 1.0).under_shadow.alpha, 0.0);
        // Shadow widths are capped in logical pixels.
        assert_eq!(curl(0.0, 2000.0, 0.5, false, 2.0).under_shadow.width, 96.0);
    }
}
