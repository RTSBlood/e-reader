//! What the reader draws and renders: displayed pages and their tiles, the
//! page turn, stretched tiles of the previous zoom, tiles to request.

use super::layout::place;
use super::reader::{Placed, ReaderView};
use super::tiles::{self, TileKey};
use super::turn::{CurlGeometry, TurnDir, curl};
use crate::cache::budgets;
use crate::filters::PageFilter;
use crate::geometry::RectF;
use crate::settings::PageTransition;
use std::time::Instant;

/// A page with the tiles to show on it.
#[derive(Debug, Clone, PartialEq)]
pub struct PageDisplay {
    pub placed: Placed,
    pub tiles: Vec<(TileKey, RectF)>,
}

/// The tiles to render, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WantedTiles {
    /// Empty during a zoom gesture, which stretches the current tiles.
    pub visible: Vec<TileKey>,
    pub preload: Vec<TileKey>,
    /// Memory of the tiles on screen, which the cache must hold.
    pub shown_bytes: usize,
}

/// A page turn on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnDisplay {
    pub style: PageTransition,
    pub dir: TurnDir,
    pub progress: f64,
    pub rtl: bool,
    /// Rectangle of the top page, which the curl is clipped to.
    pub top: RectF,
    pub curl: Option<CurlGeometry>,
}

/// Everything the interface draws for the reading area.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Display {
    pub main: Vec<PageDisplay>,
    pub under: Vec<PageDisplay>,
    /// Tiles of the previous zoom, stretched under the new ones.
    pub old: Vec<(TileKey, RectF)>,
    pub turn: Option<TurnDisplay>,
}

impl ReaderView {
    fn page_display(&self, placed: Placed, clip: Option<RectF>) -> PageDisplay {
        PageDisplay {
            placed,
            tiles: self.visible_tiles(&placed, clip),
        }
    }

    /// Tiles of `placed` that intersect the viewport, center first.
    fn visible_tiles(&self, placed: &Placed, clip: Option<RectF>) -> Vec<(TileKey, RectF)> {
        let view = RectF::new(0.0, 0.0, self.vw(), self.vh());
        let mut out = tile_rects(placed, self.epoch, self.cfg.filter)
            .into_iter()
            .filter(|(_, rect)| rect.intersects(&view) && clip.is_none_or(|c| rect.intersects(&c)))
            .collect::<Vec<_>>();
        let (cx, cy) = (self.vw() / 2.0, self.vh() / 2.0);
        let distance = |r: &RectF| (r.x + r.width / 2.0 - cx).hypot(r.y + r.height / 2.0 - cy);
        out.sort_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)));
        out
    }

    /// What to draw now.
    pub fn display(&self, now: Instant) -> Display {
        let mut display = Display::default();
        match self.turn.visual(now) {
            Some(visual) if !self.is_scroll() && !self.sizes.is_empty() => {
                let (top, under) = match visual.dir {
                    TurnDir::Forward => (self.page, self.page + 1),
                    TurnDir::Backward => (self.page.saturating_sub(1), self.page),
                };
                let top_placed = self.placed_page(top, 1.0, (0.0, 0.0));
                let mut under_placed =
                    self.placed_page(under.min(self.sizes.len() - 1), 1.0, (0.0, 0.0));
                let rtl = self.rtl();
                let mut turn = TurnDisplay {
                    style: self.cfg.transition,
                    dir: visual.dir,
                    progress: visual.progress,
                    rtl,
                    top: top_placed.rect,
                    curl: None,
                };
                let mut top_placed = top_placed;
                match self.cfg.transition {
                    PageTransition::Slide => {
                        // The page leaving goes one way, the other arrives from the other side.
                        let sign = if rtl { -1.0 } else { 1.0 };
                        let p = visual.progress;
                        let (current, other) = match visual.dir {
                            TurnDir::Forward => (-p, 1.0 - p),
                            TurnDir::Backward => (p, -(1.0 - p)),
                        };
                        let (leaving, arriving) = match visual.dir {
                            TurnDir::Forward => (&mut top_placed, &mut under_placed),
                            TurnDir::Backward => (&mut under_placed, &mut top_placed),
                        };
                        leaving.rect.x += (sign * current * self.vw()).round();
                        arriving.rect.x += (sign * other * self.vw()).round();
                        turn.top = top_placed.rect;
                    }
                    _ => {
                        turn.curl = Some(curl(
                            top_placed.rect.x,
                            top_placed.rect.width,
                            visual.fold(),
                            rtl,
                            self.scale,
                        ));
                    }
                }
                let clip = turn
                    .curl
                    .map(|c| RectF::new(c.flat.x, 0.0, c.flat.width, self.vh()));
                display.main.push(self.page_display(top_placed, clip));
                if under != top && under < self.sizes.len() {
                    display.under.push(self.page_display(under_placed, None));
                }
                display.turn = Some(turn);
            }
            _ => {
                for placed in self.placed_main() {
                    display
                        .main
                        .push(self.page_display(self.stretched(placed), None));
                }
            }
        }
        display.old = self.old_tiles(&display.main);
        display
    }

    /// Tiles of the previous zoom, mapped onto the pages' current rectangles.
    fn old_tiles(&self, main: &[PageDisplay]) -> Vec<(TileKey, RectF)> {
        let mut out = Vec::new();
        for shown in main {
            let Some(&(_, px)) = self.old.iter().find(|(page, _)| *page == shown.placed.page)
            else {
                continue;
            };
            let stretched = Placed { px, ..shown.placed };
            out.extend(self.visible_tiles(&stretched, None));
        }
        out
    }

    /// Forgets the tiles of the previous zoom (all new ones are ready, or too late).
    pub fn drop_old_tiles(&mut self) {
        self.old.clear();
        self.old_deadline = None;
    }

    /// Tiles to render: visible ones center first, then the preload, nearest
    /// first and within the memory of the tile cache. Asking for more than it
    /// holds would render the same tiles over and over.
    pub fn wanted_tiles(&self, now: Instant) -> WantedTiles {
        let display = self.display(now);
        // Also those of the zoom before, stretched until the new ones come.
        let shown_bytes = display
            .main
            .iter()
            .chain(&display.under)
            .flat_map(|p| &p.tiles)
            .chain(&display.old)
            .map(|(key, _)| key.bytes())
            .sum();
        let mut visible: Vec<TileKey> = display
            .main
            .iter()
            .chain(&display.under)
            .flat_map(|p| p.tiles.iter().map(|t| t.0))
            .collect();
        // During a zoom gesture, tiles keep their current size: nothing new to render.
        if self.live.is_some() {
            visible.clear();
        }
        dedup(&mut visible);
        let mut preload = Vec::new();
        if self.is_scroll() {
            let top = self.offset.1;
            let (ahead, behind) = if self.heading >= 0.0 {
                (self.vh(), self.vh() / 2.0)
            } else {
                (self.vh() / 2.0, self.vh())
            };
            let (x, _) = place(self.stack.width, self.viewport.0, self.offset.0);
            let band = RectF::new(0.0, -behind, self.vw(), self.vh() + behind + ahead);
            let mut near = Vec::new();
            for page in self.stack.visible(top - behind, top + self.vh() + ahead) {
                let placed = Placed {
                    page,
                    rect: RectF::new(
                        x,
                        self.stack.tops[page] - top.round(),
                        f64::from(self.stack.width),
                        f64::from(self.stack.heights[page]),
                    ),
                    px: (self.stack.width, self.stack.heights[page]),
                };
                near.extend(
                    tile_rects(&placed, self.epoch, self.cfg.filter)
                        .into_iter()
                        .filter(|(_, r)| r.intersects(&band)),
                );
            }
            // How long before a tile shows: behind the reader counts double.
            let distance = |r: &RectF| {
                let (above, below) = (-r.bottom(), r.y - self.vh());
                let (up, down) = if self.heading >= 0.0 {
                    (2.0, 1.0)
                } else {
                    (1.0, 2.0)
                };
                (above * up).max(below * down).max(0.0)
            };
            near.sort_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)));
            preload.extend(near.into_iter().map(|t| t.0));
        } else if !self.sizes.is_empty() {
            let pages = [self.page + 1, self.page.wrapping_sub(1)];
            for page in pages.into_iter().filter(|&p| p < self.sizes.len()) {
                let placed = self.placed_page(page, 1.0, (0.0, 0.0));
                preload.extend(
                    tile_rects(&placed, self.epoch, self.cfg.filter)
                        .into_iter()
                        .map(|t| t.0),
                );
            }
        }
        preload.retain(|k| !visible.contains(k));
        dedup(&mut preload);
        let mut left = PRELOAD_LIMIT.saturating_sub(shown_bytes);
        preload.retain(|k| {
            let fits = k.bytes() <= left;
            left = if fits { left - k.bytes() } else { 0 };
            fits
        });
        WantedTiles {
            visible,
            preload,
            shown_bytes,
        }
    }
}

/// Memory of the visible and preloaded tiles: the rest of the budget keeps
/// the tiles left behind.
const PRELOAD_LIMIT: usize = budgets::TILES / 5 * 4;

fn dedup(keys: &mut Vec<TileKey>) {
    let mut seen = std::collections::HashSet::new();
    keys.retain(|k| seen.insert(*k));
}

/// Every tile of a placed page with its rectangle on screen. Tile edges are
/// rounded so that neighbours share them: no gap, no overlap.
pub fn tile_rects(placed: &Placed, epoch: u64, filter: PageFilter) -> Vec<(TileKey, RectF)> {
    let (w, h) = placed.px;
    let (cols, rows) = tiles::grid(w, h);
    let sx = placed.rect.width / f64::from(w.max(1));
    let sy = placed.rect.height / f64::from(h.max(1));
    let mut out = Vec::with_capacity((cols * rows) as usize);
    for row in 0..rows {
        for col in 0..cols {
            let key = TileKey {
                epoch,
                page: placed.page as u32,
                width: w,
                height: h,
                col,
                row,
                filter,
            };
            let t = key.rect();
            let x0 = (placed.rect.x + f64::from(t.x) * sx).round();
            let x1 = (placed.rect.x + f64::from(t.right()) * sx).round();
            let y0 = (placed.rect.y + f64::from(t.y) * sy).round();
            let y1 = (placed.rect.y + f64::from(t.bottom()) * sy).round();
            out.push((key, RectF::new(x0, y0, x1 - x0, y1 - y0)));
        }
    }
    out
}
