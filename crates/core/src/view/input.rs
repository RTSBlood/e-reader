//! Recognition of taps, double taps and drags from raw pointer events.
//!
//! Positions are physical pixels; thresholds are logical pixels converted
//! with the scale factor. A tap moves less than 8 px and lasts less than
//! 400 ms. A center tap waits 250 ms for a possible second tap within 24 px,
//! which makes a double tap; side zones act at once.

use super::motion::VelocityTracker;
use std::time::{Duration, Instant};

const TAP_SLOP: f64 = 8.0;
const TAP_TIME: Duration = Duration::from_millis(400);
const DOUBLE_TAP_TIME: Duration = Duration::from_millis(250);
const DOUBLE_TAP_SLOP: f64 = 24.0;

/// Region of the reading area that received a tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Previous,
    Next,
    Center,
    ScrollUp,
    ScrollDown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    /// Tap in a side zone, reported at once.
    Tap(Zone),
    /// Single tap in the center, once no double tap can follow.
    CenterTap,
    DoubleTap {
        x: f64,
        y: f64,
    },
    /// The pointer moved past the tap threshold; `(x, y)` is where it went down.
    DragStart {
        x: f64,
        y: f64,
    },
    /// Movement since the previous event.
    Drag {
        dx: f64,
        dy: f64,
    },
    /// End of a drag, with the release velocity in physical px/s.
    DragEnd {
        vx: f64,
        vy: f64,
    },
    /// The drag was interrupted (pinch, lost pointer).
    DragCancel,
}

#[derive(Debug, Clone, Copy)]
struct Press {
    start: (f64, f64),
    last: (f64, f64),
    at: Instant,
    dragging: bool,
}

#[derive(Debug, Default)]
pub struct Recognizer {
    press: Option<Press>,
    pending: Option<(Instant, f64, f64)>,
    velocity: VelocityTracker,
    /// Physical pixels per logical pixel.
    pub scale: f64,
    /// Whether a center double tap means something (zoom is available).
    pub double_tap: bool,
    /// The next press is what remains of a gesture with several fingers: it
    /// can drag, but lifting that finger is not a tap.
    remaining_finger: bool,
}

impl Recognizer {
    pub fn new(scale: f64, double_tap: bool) -> Self {
        Recognizer {
            scale,
            double_tap,
            ..Default::default()
        }
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn down(&mut self, now: Instant, x: f64, y: f64) {
        self.press = Some(Press {
            start: (x, y),
            last: (x, y),
            at: now,
            dragging: false,
        });
        self.velocity.clear();
        self.velocity.push(now, x, y);
    }

    pub fn moved(&mut self, now: Instant, x: f64, y: f64) -> Vec<Gesture> {
        let mut out = Vec::new();
        let Some(press) = self.press.as_mut() else {
            return out;
        };
        self.velocity.push(now, x, y);
        if !press.dragging {
            let distance = (x - press.start.0).hypot(y - press.start.1);
            if distance < TAP_SLOP * self.scale {
                return out;
            }
            press.dragging = true;
            // A first tap was waiting for a second one: this is a drag instead.
            if self.pending.take().is_some() {
                out.push(Gesture::CenterTap);
            }
            out.push(Gesture::DragStart {
                x: press.start.0,
                y: press.start.1,
            });
            out.push(Gesture::Drag {
                dx: x - press.start.0,
                dy: y - press.start.1,
            });
        } else {
            out.push(Gesture::Drag {
                dx: x - press.last.0,
                dy: y - press.last.1,
            });
        }
        press.last = (x, y);
        out
    }

    /// Pointer released; `zone_of` classifies a tap position.
    pub fn up(
        &mut self,
        now: Instant,
        x: f64,
        y: f64,
        zone_of: impl Fn(f64, f64) -> Zone,
    ) -> Vec<Gesture> {
        let mut out = self.moved(now, x, y);
        let Some(press) = self.press.take() else {
            return out;
        };
        let remaining_finger = std::mem::take(&mut self.remaining_finger);
        if press.dragging {
            let (vx, vy) = self.velocity.velocity(now);
            out.push(Gesture::DragEnd { vx, vy });
            return out;
        }
        if remaining_finger || now.duration_since(press.at) >= TAP_TIME {
            if self.pending.take().is_some() {
                out.push(Gesture::CenterTap);
            }
            return out;
        }
        let (x, y) = press.start;
        match zone_of(x, y) {
            Zone::Center if self.double_tap => match self.pending.take() {
                // The second finger has to land in time, not to be lifted in time.
                Some((deadline, px, py))
                    if press.at < deadline
                        && (x - px).hypot(y - py) < DOUBLE_TAP_SLOP * self.scale =>
                {
                    out.push(Gesture::DoubleTap { x, y });
                }
                Some(_) => {
                    out.push(Gesture::CenterTap);
                    self.pending = Some((now + DOUBLE_TAP_TIME, x, y));
                }
                None => self.pending = Some((now + DOUBLE_TAP_TIME, x, y)),
            },
            Zone::Center => out.push(Gesture::CenterTap),
            side => {
                if self.pending.take().is_some() {
                    out.push(Gesture::CenterTap);
                }
                out.push(Gesture::Tap(side));
            }
        }
        out
    }

    /// A second finger landed: nothing of what follows is a tap, until every
    /// finger is lifted.
    pub fn several_fingers(&mut self) -> Vec<Gesture> {
        let gestures = self.cancel();
        self.pending = None;
        self.remaining_finger = true;
        gestures
    }

    /// Forgets the current press; a drag in progress is cancelled.
    pub fn cancel(&mut self) -> Vec<Gesture> {
        self.remaining_finger = false;
        match self.press.take() {
            Some(press) if press.dragging => vec![Gesture::DragCancel],
            _ => Vec::new(),
        }
    }

    /// Resolves a waiting center tap once its delay has passed, unless a
    /// second press is in progress: its release decides.
    pub fn poll(&mut self, now: Instant) -> Vec<Gesture> {
        match self.pending {
            Some((deadline, ..)) if now >= deadline && self.press.is_none() => {
                self.pending = None;
                vec![Gesture::CenterTap]
            }
            _ => Vec::new(),
        }
    }

    /// When [`Recognizer::poll`] has something to resolve.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending
            .filter(|_| self.press.is_none())
            .map(|(deadline, ..)| deadline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn center(_: f64, _: f64) -> Zone {
        Zone::Center
    }

    #[test]
    fn single_center_tap_waits_for_a_double_tap() {
        let t0 = Instant::now();
        let mut r = Recognizer::new(1.0, true);
        r.down(t0, 100.0, 100.0);
        assert!(r.up(t0 + ms(80), 102.0, 101.0, center).is_empty());
        assert!(r.poll(t0 + ms(200)).is_empty());
        assert_eq!(r.poll(t0 + ms(340)), vec![Gesture::CenterTap]);
    }

    #[test]
    fn two_close_taps_make_a_double_tap() {
        let t0 = Instant::now();
        let mut r = Recognizer::new(1.0, true);
        r.down(t0, 100.0, 100.0);
        r.up(t0 + ms(50), 100.0, 100.0, center);
        r.down(t0 + ms(150), 110.0, 105.0);
        assert_eq!(
            r.up(t0 + ms(200), 110.0, 105.0, center),
            vec![Gesture::DoubleTap { x: 110.0, y: 105.0 }]
        );
        assert!(r.poll(t0 + ms(1000)).is_empty());
    }

    #[test]
    fn side_taps_are_immediate_and_slow_presses_are_not_taps() {
        let t0 = Instant::now();
        let mut r = Recognizer::new(1.0, true);
        r.down(t0, 5.0, 5.0);
        assert_eq!(
            r.up(t0 + ms(50), 5.0, 5.0, |_, _| Zone::Next),
            vec![Gesture::Tap(Zone::Next)]
        );
        r.down(t0, 5.0, 5.0);
        assert!(r.up(t0 + ms(500), 5.0, 5.0, |_, _| Zone::Next).is_empty());
        let mut no_zoom = Recognizer::new(1.0, false);
        no_zoom.down(t0, 5.0, 5.0);
        assert_eq!(
            no_zoom.up(t0 + ms(50), 5.0, 5.0, center),
            vec![Gesture::CenterTap]
        );
    }

    #[test]
    fn drags_start_past_the_threshold_and_report_velocity() {
        let t0 = Instant::now();
        let mut r = Recognizer::new(2.0, true);
        r.down(t0, 0.0, 0.0);
        assert!(r.moved(t0 + ms(10), 0.0, 15.0).is_empty()); // under 8 lp × 2
        let start = r.moved(t0 + ms(20), 0.0, 20.0);
        assert_eq!(
            start,
            vec![
                Gesture::DragStart { x: 0.0, y: 0.0 },
                Gesture::Drag { dx: 0.0, dy: 20.0 }
            ]
        );
        assert_eq!(
            r.moved(t0 + ms(30), 0.0, 30.0),
            vec![Gesture::Drag { dx: 0.0, dy: 10.0 }]
        );
        let end = r.up(t0 + ms(40), 0.0, 40.0, center);
        match end.last() {
            Some(Gesture::DragEnd { vy, .. }) => assert!(*vy > 900.0, "{vy}"),
            other => panic!("{other:?}"),
        }
        r.down(t0, 0.0, 0.0);
        r.moved(t0 + ms(10), 50.0, 0.0);
        assert_eq!(r.cancel(), vec![Gesture::DragCancel]);
    }
}
