//! State of the reader: layout, position, zoom and page turning, and what
//! to display and render for it. Input handling is in `control`.

use super::Anchor;
use super::input::Recognizer;
use super::layout::{Stack, paged_size, place};
use super::motion::Motion;
use super::turn::{TurnDir, TurnMachine};
use crate::filters::PageFilter;
use crate::geometry::{PageSize, RectF};
use crate::settings::{Direction, Fit, PageTransition, ReadingMode};
use std::time::{Duration, Instant};

pub const MIN_ZOOM: f64 = 1.0;
pub const MAX_ZOOM: f64 = 5.0;
/// How long stretched tiles of the previous zoom stay under the new ones.
const OLD_TILES_TIMEOUT: Duration = Duration::from_millis(1500);

/// Settings of the reader that change its layout.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewConfig {
    pub mode: ReadingMode,
    pub fit: Fit,
    pub direction: Direction,
    pub transition: PageTransition,
    pub tap_zones: bool,
    /// Widest page in scroll mode, logical pixels.
    pub scroll_max_width: f64,
    /// Space between pages in scroll mode, logical pixels.
    pub scroll_gap: f64,
    pub zoom_enabled: bool,
    pub filter: PageFilter,
}

/// A page on screen: its displayed rectangle (viewport pixels) and the size
/// it is rendered at (it differs while a zoom gesture stretches it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub page: usize,
    pub rect: RectF,
    pub px: (u32, u32),
}

/// Space above a line shown on purpose, as a fraction of the view.
const LINE_MARGIN: f64 = 0.1;

/// Something the interface must react to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    ToggleOverlay,
    StartReached,
    EndReached,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LiveZoom {
    pub factor: f64,
    pub focal: (f64, f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum DragKind {
    None,
    Move,
    Turn { dir: TurnDir, distance: f64 },
    Ignored,
}

pub struct ReaderView {
    pub(crate) cfg: ViewConfig,
    pub(crate) sizes: Vec<PageSize>,
    pub(crate) viewport: (u32, u32),
    pub(crate) scale: f64,
    pub(crate) epoch: u64,
    pub(crate) zoom: f64,
    pub(crate) stack: Stack,
    /// Scroll mode: position of the viewport in the stack.
    pub(crate) offset: (f64, f64),
    /// Paged mode: current page and how far it is panned.
    pub(crate) page: usize,
    pub(crate) pan: (f64, f64),
    pub(crate) motion: Motion,
    pub(crate) live: Option<LiveZoom>,
    pub(crate) zoom_animation: Option<super::control::ZoomAnimation>,
    pub(crate) wheel_commit: Option<Instant>,
    pub(crate) wheel_turn: f64,
    pub(crate) old: Vec<(usize, (u32, u32))>,
    pub(crate) old_deadline: Option<Instant>,
    pub(crate) turn: TurnMachine,
    pub(crate) drag: DragKind,
    pub(crate) input: Recognizer,
    /// Direction of the latest scrolling, to preload ahead.
    pub(crate) heading: f64,
    /// Position asked for, until the reader moves. The view may not be able
    /// to show it yet (pages still estimated) or exactly (a page that fits
    /// the screen has no middle): it is kept so that nothing is lost.
    pub(crate) wanted: Option<Anchor>,
}

impl ReaderView {
    pub fn new(
        cfg: ViewConfig,
        sizes: Vec<PageSize>,
        viewport: (u32, u32),
        scale: f64,
        epoch: u64,
    ) -> Self {
        let mut view = ReaderView {
            turn: TurnMachine::new(cfg.transition),
            input: Recognizer::new(scale, cfg.zoom_enabled),
            cfg,
            sizes,
            viewport,
            scale: scale.max(0.1),
            epoch,
            zoom: 1.0,
            stack: Stack::default(),
            offset: (0.0, 0.0),
            page: 0,
            pan: (0.0, 0.0),
            motion: Motion::Still,
            live: None,
            zoom_animation: None,
            wheel_commit: None,
            wheel_turn: 0.0,
            old: Vec::new(),
            old_deadline: None,
            drag: DragKind::None,
            heading: 1.0,
            wanted: None,
        };
        view.relayout();
        view
    }

    pub fn config(&self) -> &ViewConfig {
        &self.cfg
    }

    pub fn page_count(&self) -> usize {
        self.sizes.len()
    }

    pub fn page_size(&self, page: usize) -> PageSize {
        self.sizes
            .get(page)
            .copied()
            .unwrap_or(PageSize::new(1.0, 1.0, false))
    }

    /// Zooms around the center of the view.
    pub fn set_zoom(&mut self, zoom: f64) {
        self.apply_zoom(zoom, (self.vw() / 2.0, self.vh() / 2.0));
    }

    /// Shows a page turn frozen at `progress`, for snapshots.
    pub fn preview_turn(&mut self, dir: TurnDir, progress: f64) {
        self.turn.drag(dir, progress);
    }

    pub fn zoom(&self) -> f64 {
        self.zoom * self.live.map_or(1.0, |l| l.factor)
    }

    pub(crate) fn is_scroll(&self) -> bool {
        self.cfg.mode == ReadingMode::Scroll
    }

    pub(crate) fn rtl(&self) -> bool {
        self.cfg.direction == Direction::Rtl
    }

    pub(crate) fn vw(&self) -> f64 {
        f64::from(self.viewport.0)
    }

    pub(crate) fn vh(&self) -> f64 {
        f64::from(self.viewport.1)
    }

    pub(crate) fn content_width(&self) -> f64 {
        self.vw().min(self.cfg.scroll_max_width * self.scale)
    }

    /// Recomputes the scroll stack at the current zoom.
    pub(crate) fn relayout(&mut self) {
        let gap = (self.cfg.scroll_gap * self.scale).round() as u32;
        self.stack = Stack::new(&self.sizes, self.content_width(), self.zoom, gap);
        self.page = self.page.min(self.sizes.len().saturating_sub(1));
        self.clamp_position();
    }

    pub(crate) fn scroll_max(&self) -> (f64, f64) {
        (
            (f64::from(self.stack.width) - self.vw()).max(0.0),
            (self.stack.total - self.vh()).max(0.0),
        )
    }

    pub(crate) fn paged_px(&self, page: usize, zoom: f64) -> (u32, u32) {
        match self.sizes.get(page) {
            Some(size) => paged_size(*size, self.viewport, self.cfg.fit, zoom),
            None => (1, 1),
        }
    }

    pub(crate) fn pan_max(&self) -> (f64, f64) {
        let (w, h) = self.paged_px(self.page, self.zoom);
        (
            (f64::from(w) - self.vw()).max(0.0),
            (f64::from(h) - self.vh()).max(0.0),
        )
    }

    /// Keeps the position within the content; returns which axes were out of it.
    pub(crate) fn clamp_position(&mut self) -> (bool, bool) {
        let before = (self.offset, self.pan);
        let (mx, my) = self.scroll_max();
        self.offset = (self.offset.0.clamp(0.0, mx), self.offset.1.clamp(0.0, my));
        let (px, py) = self.pan_max();
        self.pan = (self.pan.0.clamp(0.0, px), self.pan.1.clamp(0.0, py));
        (
            before.0.0 != self.offset.0 || before.1.0 != self.pan.0,
            before.0.1 != self.offset.1 || before.1.1 != self.pan.1,
        )
    }

    /// The current page: the one under the vertical center in scroll mode.
    pub fn current_page(&self) -> usize {
        if self.is_scroll() {
            self.stack.page_at(self.offset.1 + self.vh() / 2.0)
        } else {
            self.page
        }
    }

    /// Reading position: the one asked for, or once the reader moved, the
    /// page and fraction of it at the top edge of the view.
    pub fn anchor(&self) -> Anchor {
        self.wanted.unwrap_or_else(|| self.shown_anchor())
    }

    /// Page and fraction of it at the top edge of the view.
    pub fn shown_anchor(&self) -> Anchor {
        if self.is_scroll() {
            let (page, frac) = self.stack.anchor_at(self.offset.1);
            Anchor::Fixed {
                page: page as u32,
                frac,
            }
        } else {
            let (_, h) = self.paged_px(self.page, self.zoom);
            let frac = (self.pan.1 / f64::from(h.max(1))) as f32;
            Anchor::Fixed {
                page: self.page as u32,
                frac,
            }
            .sanitized()
        }
    }

    /// Moves to `anchor` at once.
    pub fn restore(&mut self, anchor: Anchor) {
        let Anchor::Fixed { page, frac } = anchor.sanitized() else {
            return;
        };
        let page = (page as usize).min(self.sizes.len().saturating_sub(1));
        self.motion = Motion::Still;
        self.wanted = Some(Anchor::Fixed {
            page: page as u32,
            frac,
        });
        if self.is_scroll() {
            self.offset.1 = self.stack.offset_of(page, frac);
        } else {
            self.page = page;
            let (_, h) = self.paged_px(page, self.zoom);
            self.pan = (0.0, f64::from(frac) * f64::from(h));
        }
        self.clamp_position();
    }

    /// Moves to a line of the document: a little below the top of the view
    /// in scroll mode, at the top of its page otherwise.
    pub fn show_line(&mut self, anchor: Anchor) {
        if self.is_scroll() {
            self.restore(anchor);
            self.offset.1 -= LINE_MARGIN * self.vh();
            self.clamp_position();
        } else if let Anchor::Fixed { page, .. } = anchor {
            self.goto(page as usize);
        }
    }

    /// Runs `change` and puts the reader back on the same position.
    fn anchored(&mut self, change: impl FnOnce(&mut Self)) {
        let anchor = self.anchor();
        // The point across the page at the center of the view, for a zoomed one.
        let width = self.shown_width();
        let across = if width <= self.vw() {
            0.5
        } else {
            (self.left() + self.vw() / 2.0) / width
        };
        change(self);
        self.relayout();
        self.restore(anchor);
        let left = across * self.shown_width() - self.vw() / 2.0;
        if self.is_scroll() {
            self.offset.0 = left;
        } else {
            self.pan.0 = left;
        }
        self.clamp_position();
    }

    fn left(&self) -> f64 {
        if self.is_scroll() {
            self.offset.0
        } else {
            self.pan.0
        }
    }

    /// Width of the content at the current zoom.
    fn shown_width(&self) -> f64 {
        f64::from(if self.is_scroll() {
            self.stack.width
        } else {
            self.paged_px(self.page, self.zoom).0
        })
    }

    pub fn resize(&mut self, viewport: (u32, u32), scale: f64) {
        if viewport == self.viewport && scale == self.scale {
            return;
        }
        self.anchored(|v| {
            v.viewport = viewport;
            v.scale = scale.max(0.1);
            v.input.scale = v.scale;
        });
    }

    /// Real sizes of some pages, measured in the background: what is on
    /// screen stays in place and goes on moving.
    pub fn update_sizes(&mut self, changes: &[(usize, PageSize)]) {
        let anchor = self.anchor();
        let (offset, pan, motion) = (self.offset, self.pan, self.motion);
        for &(page, size) in changes {
            if let Some(slot) = self.sizes.get_mut(page) {
                *slot = size;
            }
        }
        self.relayout();
        if self.is_scroll() {
            let moving = motion.is_moving() || self.drag != DragKind::None;
            self.restore(anchor);
            self.offset.0 = offset.0;
            if moving {
                self.wanted = None;
            }
            self.motion = motion;
            self.motion.shift((0.0, self.offset.1 - offset.1));
        } else if self.wanted.is_some() {
            self.restore(anchor);
        } else {
            self.pan = pan;
        }
        self.clamp_position();
        // The content may have become shorter than where the scrolling goes.
        self.motion.clamp_target(if self.is_scroll() {
            self.scroll_max()
        } else {
            self.pan_max()
        });
    }

    pub fn set_config(&mut self, cfg: ViewConfig) {
        if cfg == self.cfg {
            return;
        }
        self.anchored(|v| {
            if cfg.mode != v.cfg.mode {
                v.zoom = 1.0;
                v.pan = (0.0, 0.0);
            }
            v.turn = TurnMachine::new(cfg.transition);
            v.input.double_tap = cfg.zoom_enabled;
            v.cfg = cfg;
        });
    }

    /// Jumps to the top of `page`.
    pub fn goto(&mut self, page: usize) {
        self.turn.finish_now();
        self.turn.cancel();
        self.drag = DragKind::None;
        if !self.is_scroll() && page != self.page {
            self.zoom = 1.0;
            self.live = None;
        }
        self.restore(Anchor::Fixed {
            page: page as u32,
            frac: 0.0,
        });
    }

    /// Sets the zoom, keeping the document point under `focal` in place.
    pub(crate) fn apply_zoom(&mut self, zoom: f64, focal: (f64, f64)) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let before: Vec<Placed> = self.placed_main();
        let Some(target) = before
            .iter()
            .find(|p| {
                p.rect.x <= focal.0
                    && focal.0 < p.rect.right()
                    && p.rect.y <= focal.1
                    && focal.1 < p.rect.bottom()
            })
            .or(before.first())
            .copied()
        else {
            self.zoom = zoom;
            self.relayout();
            return;
        };
        let fx = (focal.0 - target.rect.x) / target.rect.width;
        let fy = (focal.1 - target.rect.y) / target.rect.height;
        if (zoom - self.zoom).abs() > 1e-9 {
            // Tiles still kept from the zoom before: those of the current one
            // are not all drawn, the older ones remain the best to stretch.
            for placed in &before {
                if !self.old.iter().any(|(page, _)| *page == placed.page) {
                    self.old.push((placed.page, placed.px));
                }
            }
            self.old_deadline = Some(Instant::now() + OLD_TILES_TIMEOUT);
        }
        self.wanted = None;
        self.zoom = zoom;
        self.motion = Motion::Still;
        self.relayout();
        if self.is_scroll() {
            let page = target.page.min(self.stack.len().saturating_sub(1));
            self.offset.0 = fx * f64::from(self.stack.width) - focal.0;
            self.offset.1 =
                self.stack.tops[page] + fy * f64::from(self.stack.heights[page]) - focal.1;
        } else {
            let (w, h) = self.paged_px(self.page, self.zoom);
            self.pan = (fx * f64::from(w) - focal.0, fy * f64::from(h) - focal.1);
        }
        self.clamp_position();
    }

    /// Pages of the main layer, without any page turn.
    pub(crate) fn placed_main(&self) -> Vec<Placed> {
        if self.is_scroll() {
            let (x, _) = place(self.stack.width, self.viewport.0, self.offset.0);
            let top = self.offset.1.round();
            self.stack
                .visible(top, top + self.vh())
                .map(|page| Placed {
                    page,
                    rect: RectF::new(
                        x,
                        self.stack.tops[page] - top,
                        f64::from(self.stack.width),
                        f64::from(self.stack.heights[page]),
                    ),
                    px: (self.stack.width, self.stack.heights[page]),
                })
                .collect()
        } else if self.sizes.is_empty() {
            Vec::new()
        } else {
            vec![self.placed_page(self.page, self.zoom, self.pan)]
        }
    }

    pub(crate) fn placed_page(&self, page: usize, zoom: f64, pan: (f64, f64)) -> Placed {
        let (w, h) = self.paged_px(page, zoom);
        let (x, _) = place(w, self.viewport.0, pan.0);
        let (y, _) = place(h, self.viewport.1, pan.1);
        Placed {
            page,
            rect: RectF::new(x, y, f64::from(w), f64::from(h)),
            px: (w, h),
        }
    }

    /// Stretches a placed page around the focal point of a zoom gesture.
    pub(crate) fn stretched(&self, placed: Placed) -> Placed {
        match self.live {
            Some(LiveZoom { factor, focal }) => {
                let r = placed.rect;
                let x = focal.0 + (r.x - focal.0) * factor;
                let y = focal.1 + (r.y - focal.1) * factor;
                Placed {
                    rect: RectF::new(
                        x.round(),
                        y.round(),
                        (r.width * factor).round(),
                        (r.height * factor).round(),
                    ),
                    ..placed
                }
            }
            None => placed,
        }
    }
}
