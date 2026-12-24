//! Input handling of the reader: pointer, wheel, pinch and keys, and the
//! per-frame advance of animations.

use super::input::{Gesture, Zone};
use super::motion::Motion;
use super::reader::{DragKind, LiveZoom, MAX_ZOOM, MIN_ZOOM, ReaderView, Signal};
use super::turn::{Completed, TurnDir};
use std::time::{Duration, Instant};

/// Logical pixels per wheel notch.
pub const WHEEL_NOTCH: f64 = 110.0;
/// Logical pixels per arrow key press in scroll mode.
const KEY_STEP: f64 = 120.0;
const WHEEL_ZOOM_COMMIT: Duration = Duration::from_millis(150);
const DOUBLE_TAP_ZOOM: f64 = 2.5;
const ZOOM_ANIMATION: Duration = Duration::from_millis(200);

/// Navigation keys, already decoded by the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKey {
    Left,
    Right,
    PageDown,
    PageUp,
    Up,
    Down,
    Home,
    End,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

#[derive(Clone, Copy)]
struct Zones {
    scroll: bool,
    rtl: bool,
    enabled: bool,
    size: (f64, f64),
}

impl Zones {
    fn zone(&self, x: f64, y: f64) -> Zone {
        if !self.enabled {
            return Zone::Center;
        }
        if self.scroll {
            let f = y / self.size.1;
            return if f < 0.25 {
                Zone::ScrollUp
            } else if f > 0.75 {
                Zone::ScrollDown
            } else {
                Zone::Center
            };
        }
        let f = x / self.size.0;
        let (left, right) = if self.rtl {
            (Zone::Next, Zone::Previous)
        } else {
            (Zone::Previous, Zone::Next)
        };
        if f < 0.3 {
            left
        } else if f > 0.7 {
            right
        } else {
            Zone::Center
        }
    }
}

/// An animated zoom (double tap): the live factor goes from 1 to `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ZoomAnimation {
    start: Instant,
    to: f64,
    focal: (f64, f64),
}

impl ReaderView {
    fn zones(&self) -> Zones {
        Zones {
            scroll: self.is_scroll(),
            rtl: self.rtl(),
            enabled: self.cfg.tap_zones,
            size: (self.vw(), self.vh()),
        }
    }

    pub fn pointer_down(&mut self, now: Instant, x: f64, y: f64) {
        // A new touch stops any inertia.
        self.motion = Motion::Still;
        self.input.down(now, x, y);
    }

    pub fn pointer_moved(&mut self, now: Instant, x: f64, y: f64) -> Vec<Signal> {
        let gestures = self.input.moved(now, x, y);
        self.apply(now, gestures)
    }

    pub fn pointer_up(&mut self, now: Instant, x: f64, y: f64) -> Vec<Signal> {
        let zones = self.zones();
        let gestures = self.input.up(now, x, y, |x, y| zones.zone(x, y));
        self.apply(now, gestures)
    }

    pub fn pointer_cancel(&mut self, now: Instant) {
        let gestures = self.input.cancel();
        self.apply(now, gestures);
    }

    /// A second finger landed: the first one was not a tap.
    pub fn second_finger(&mut self, now: Instant) {
        let gestures = self.input.several_fingers();
        self.apply(now, gestures);
    }

    /// Resolves what waits on time: a center tap, a wheel zoom, old tiles.
    pub fn poll(&mut self, now: Instant) -> Vec<Signal> {
        let gestures = self.input.poll(now);
        let signals = self.apply(now, gestures);
        if self.wheel_commit.is_some_and(|at| now >= at) {
            self.wheel_commit = None;
            self.commit_live_zoom();
        }
        if self.old_deadline.is_some_and(|at| now >= at) {
            self.drop_old_tiles();
        }
        signals
    }

    /// Next time [`ReaderView::poll`] has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        [self.input.deadline(), self.wheel_commit, self.old_deadline]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn is_animating(&self) -> bool {
        self.motion.is_moving() || self.turn.is_animating() || self.zoom_animation.is_some()
    }

    fn apply(&mut self, now: Instant, gestures: Vec<Gesture>) -> Vec<Signal> {
        let mut signals = Vec::new();
        for gesture in gestures {
            match gesture {
                Gesture::Tap(Zone::Next) => signals.extend(self.turn_page(now, TurnDir::Forward)),
                Gesture::Tap(Zone::Previous) => {
                    signals.extend(self.turn_page(now, TurnDir::Backward))
                }
                Gesture::Tap(Zone::ScrollUp) => self.scroll_by(now, -0.85 * self.vh()),
                Gesture::Tap(Zone::ScrollDown) => self.scroll_by(now, 0.85 * self.vh()),
                Gesture::Tap(Zone::Center) | Gesture::CenterTap => {
                    signals.push(Signal::ToggleOverlay)
                }
                Gesture::DoubleTap { x, y } => self.toggle_zoom(now, (x, y)),
                Gesture::DragStart { .. } => self.drag = DragKind::None,
                Gesture::Drag { dx, dy } => signals.extend(self.drag_by(dx, dy)),
                Gesture::DragEnd { vx, vy } => self.drag_end(now, vx, vy),
                Gesture::DragCancel => {
                    self.turn.cancel();
                    self.drag = DragKind::None;
                }
            }
        }
        signals
    }

    fn drag_by(&mut self, dx: f64, dy: f64) -> Option<Signal> {
        if self.live.is_some() {
            return None;
        }
        if self.drag == DragKind::None {
            let turning = !self.is_scroll() && self.zoom <= MIN_ZOOM && dx.abs() > dy.abs();
            if !turning {
                self.drag = DragKind::Move;
            } else {
                // The page being turned is the current one from now on.
                if let Some(done) = self.turn.finish_now() {
                    self.complete(done);
                }
                let forward = (dx < 0.0) != self.rtl();
                let dir = if forward {
                    TurnDir::Forward
                } else {
                    TurnDir::Backward
                };
                if let Some(signal) = self.edge(dir) {
                    self.drag = DragKind::Ignored;
                    return Some(signal);
                }
                self.drag = DragKind::Turn { dir, distance: 0.0 };
            }
        }
        match self.drag {
            DragKind::Move => self.move_by(-dx, -dy),
            DragKind::Turn { dir, distance } => {
                let distance = distance + dx;
                self.drag = DragKind::Turn { dir, distance };
                // A forward turn follows a finger going toward the binding.
                let toward = if (dir == TurnDir::Forward) != self.rtl() {
                    -1.0
                } else {
                    1.0
                };
                let progress = (distance * toward / self.vw().max(1.0)).max(0.0);
                self.turn.drag(dir, progress);
            }
            DragKind::Ignored | DragKind::None => {}
        }
        None
    }

    fn drag_end(&mut self, now: Instant, vx: f64, vy: f64) {
        match self.drag {
            DragKind::Move => {
                let (position, max) = if self.is_scroll() {
                    (self.offset, self.scroll_max())
                } else {
                    (self.pan, self.pan_max())
                };
                // A finger never moves straight: only the axes with room count.
                let velocity = (
                    if max.0 > 0.0 { -vx } else { 0.0 },
                    if max.1 > 0.0 { -vy } else { 0.0 },
                );
                self.motion = Motion::fling(now, position, velocity, self.scale);
            }
            DragKind::Turn { dir, .. } => {
                let toward = if (dir == TurnDir::Forward) != self.rtl() {
                    -1.0
                } else {
                    1.0
                };
                if let Some(done) = self.turn.release(now, vx * toward / self.scale) {
                    self.complete(done);
                }
            }
            DragKind::Ignored | DragKind::None => {}
        }
        self.drag = DragKind::None;
    }

    /// Moves the content: offset in scroll mode, pan in paged mode.
    fn move_by(&mut self, dx: f64, dy: f64) {
        if dy != 0.0 {
            self.heading = dy.signum();
        }
        self.wanted = None;
        if self.is_scroll() {
            self.offset = (self.offset.0 + dx, self.offset.1 + dy);
        } else {
            self.pan = (self.pan.0 + dx, self.pan.1 + dy);
        }
        self.clamp_position();
    }

    fn scroll_by(&mut self, now: Instant, dy: f64) {
        if dy != 0.0 {
            self.heading = dy.signum();
        }
        let (position, max) = if self.is_scroll() {
            (self.offset, self.scroll_max())
        } else {
            (self.pan, self.pan_max())
        };
        self.motion.nudge(now, position, (0.0, dy));
        self.motion.clamp_target(max);
    }

    /// Signal for a turn that would leave the document.
    fn edge(&self, dir: TurnDir) -> Option<Signal> {
        match dir {
            TurnDir::Forward if self.page + 1 >= self.page_count() => Some(Signal::EndReached),
            TurnDir::Backward if self.page == 0 => Some(Signal::StartReached),
            _ => None,
        }
    }

    /// Turns a whole page (paged mode) or scrolls to the next one.
    fn turn_page(&mut self, now: Instant, dir: TurnDir) -> Option<Signal> {
        if self.sizes.is_empty() {
            return None;
        }
        if self.is_scroll() {
            // From where the previous turn is going, if it is not there yet.
            let from = self.motion.target(self.offset);
            let current = self.stack.page_at(from.1 + 1.0);
            let target = match dir {
                TurnDir::Forward if current + 1 < self.stack.len() => current + 1,
                TurnDir::Forward => return Some(Signal::EndReached),
                TurnDir::Backward if from.1 > self.stack.tops[current] + 1.0 => current,
                TurnDir::Backward if current > 0 => current - 1,
                TurnDir::Backward => return Some(Signal::StartReached),
            };
            let top = self.stack.tops[target];
            self.heading = (top - self.offset.1).signum();
            self.motion.glide_to(now, (from.0, top));
            self.motion.clamp_target(self.scroll_max());
            return None;
        }
        if let Some(done) = self.turn.finish_now() {
            self.complete(done);
        }
        if let Some(signal) = self.edge(dir) {
            return Some(signal);
        }
        self.reset_zoom();
        if let Some(done) = self.turn.start(now, dir) {
            self.complete(done);
        }
        None
    }

    fn reset_zoom(&mut self) {
        // A motion of the page left would go on over the new one.
        self.motion = Motion::Still;
        self.live = None;
        self.zoom_animation = None;
        self.wheel_commit = None;
        if self.zoom != MIN_ZOOM {
            self.zoom = MIN_ZOOM;
            self.drop_old_tiles();
            self.relayout();
        }
        self.pan = (0.0, 0.0);
    }

    /// Applies the end of a page turn.
    fn complete(&mut self, done: Completed) {
        if !done.committed {
            return;
        }
        let last = self.page_count().saturating_sub(1);
        self.wanted = None;
        self.page = match done.dir {
            TurnDir::Forward => (self.page + 1).min(last),
            TurnDir::Backward => self.page.saturating_sub(1),
        };
        self.reset_zoom();
    }

    fn toggle_zoom(&mut self, now: Instant, focal: (f64, f64)) {
        if !self.cfg.zoom_enabled {
            return;
        }
        let to = if self.zoom > MIN_ZOOM {
            MIN_ZOOM / self.zoom
        } else {
            DOUBLE_TAP_ZOOM
        };
        self.zoom_animation = Some(ZoomAnimation {
            start: now,
            to,
            focal,
        });
        self.live = Some(LiveZoom { factor: 1.0, focal });
    }

    fn commit_live_zoom(&mut self) {
        if let Some(LiveZoom { factor, focal }) = self.live.take() {
            self.apply_zoom(self.zoom * factor, focal);
        }
    }

    /// Wheel or touchpad scrolling; `delta` is in logical pixels, positive
    /// toward the end of the document. With `ctrl`, zooms around `at`.
    pub fn wheel(
        &mut self,
        now: Instant,
        delta: f64,
        ctrl: bool,
        at: (f64, f64),
    ) -> Option<Signal> {
        if ctrl {
            if self.cfg.zoom_enabled {
                let current = self.live.map_or(1.0, |l| l.factor);
                let wanted = self.zoom * current * 1.1f64.powf(-delta / WHEEL_NOTCH);
                let factor = wanted.clamp(MIN_ZOOM, MAX_ZOOM) / self.zoom;
                self.live = Some(LiveZoom { factor, focal: at });
                self.wheel_commit = Some(now + WHEEL_ZOOM_COMMIT);
            }
            return None;
        }
        if !self.is_scroll() && self.zoom <= MIN_ZOOM && self.pan_max().1 <= 0.0 {
            // One notch turns one page.
            self.wheel_turn += delta;
            if self.wheel_turn.abs() >= WHEEL_NOTCH / 2.0 {
                let dir = if self.wheel_turn > 0.0 {
                    TurnDir::Forward
                } else {
                    TurnDir::Backward
                };
                self.wheel_turn = 0.0;
                return self.turn_page(now, dir);
            }
            return None;
        }
        self.scroll_by(now, delta * self.scale);
        None
    }

    pub fn pinch_start(&mut self, now: Instant, center: (f64, f64)) {
        if !self.cfg.zoom_enabled {
            return;
        }
        self.second_finger(now);
        self.turn.cancel();
        // The end of a page turn would undo the zoom.
        if let Some(done) = self.turn.finish_now() {
            self.complete(done);
        }
        self.motion = Motion::Still;
        self.live = Some(LiveZoom {
            factor: 1.0,
            focal: center,
        });
    }

    /// `scale` is cumulative since the start of the pinch.
    pub fn pinch_update(&mut self, scale: f64, center: (f64, f64)) {
        if self.live.is_none() || !scale.is_finite() {
            return;
        }
        let factor = (self.zoom * scale).clamp(MIN_ZOOM, MAX_ZOOM) / self.zoom;
        self.live = Some(LiveZoom {
            factor,
            focal: center,
        });
    }

    pub fn pinch_end(&mut self) {
        self.commit_live_zoom();
    }

    pub fn key(&mut self, now: Instant, key: NavKey) -> Option<Signal> {
        let center = (self.vw() / 2.0, self.vh() / 2.0);
        let (next, previous) = if self.rtl() {
            (NavKey::Left, NavKey::Right)
        } else {
            (NavKey::Right, NavKey::Left)
        };
        match key {
            k if k == next => return self.turn_page(now, TurnDir::Forward),
            k if k == previous => return self.turn_page(now, TurnDir::Backward),
            NavKey::PageDown | NavKey::PageUp => {
                let forward = key == NavKey::PageDown;
                if self.is_scroll() {
                    self.scroll_by(now, if forward { 0.9 } else { -0.9 } * self.vh());
                } else {
                    return self.turn_page(
                        now,
                        if forward {
                            TurnDir::Forward
                        } else {
                            TurnDir::Backward
                        },
                    );
                }
            }
            NavKey::Up => self.scroll_by(now, -KEY_STEP * self.scale),
            NavKey::Down => self.scroll_by(now, KEY_STEP * self.scale),
            NavKey::Home => self.goto(0),
            NavKey::End => self.goto(self.page_count().saturating_sub(1)),
            NavKey::ZoomIn if self.cfg.zoom_enabled => self.apply_zoom(self.zoom * 1.25, center),
            NavKey::ZoomOut if self.cfg.zoom_enabled => self.apply_zoom(self.zoom / 1.25, center),
            NavKey::ZoomReset if self.cfg.zoom_enabled => self.apply_zoom(MIN_ZOOM, center),
            _ => {}
        }
        None
    }

    /// Advances the animations to `now`.
    pub fn frame(&mut self, now: Instant) {
        if self.motion.is_moving() {
            if self.is_scroll() {
                self.offset = self.motion.step(now, self.offset, self.scale);
            } else {
                self.pan = self.motion.step(now, self.pan, self.scale);
            }
            self.wanted = None;
            // An edge stops the motion along its axis.
            let stopped = self.clamp_position();
            let position = if self.is_scroll() {
                self.offset
            } else {
                self.pan
            };
            self.motion.stop_axes(position, stopped);
        }
        if let Some(done) = self.turn.step(now) {
            self.complete(done);
        }
        if let Some(animation) = self.zoom_animation {
            let t = (now.saturating_duration_since(animation.start).as_secs_f64()
                / ZOOM_ANIMATION.as_secs_f64())
            .min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let factor = 1.0 + (animation.to - 1.0) * eased;
            self.live = Some(LiveZoom {
                factor,
                focal: animation.focal,
            });
            if t >= 1.0 {
                self.zoom_animation = None;
                self.commit_live_zoom();
            }
        }
    }
}
