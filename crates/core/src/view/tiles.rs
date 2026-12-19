//! Cutting a displayed page into tiles.
//!
//! A page of `W × H` physical pixels is split into `ceil(W / 1536)` columns
//! and `ceil(H / 1024)` rows; tile `(c, r)` covers
//! `x ∈ [floor(c·W/cols), floor((c+1)·W/cols))`, likewise in `y`, so that the
//! tiles cover the page exactly, without gap or overlap.

use crate::filters::PageFilter;
use crate::geometry::RectPx;

pub const TILE_MAX_WIDTH: u32 = 1536;
pub const TILE_MAX_HEIGHT: u32 = 1024;

/// Number of columns and rows of a page of `width × height` pixels.
pub fn grid(width: u32, height: u32) -> (u32, u32) {
    (
        width.div_ceil(TILE_MAX_WIDTH).max(1),
        height.div_ceil(TILE_MAX_HEIGHT).max(1),
    )
}

fn split(length: u32, parts: u32, index: u32) -> (u32, u32) {
    let at = |i: u32| (u64::from(i) * u64::from(length) / u64::from(parts)) as u32;
    let start = at(index);
    (start, at(index + 1) - start)
}

/// Rectangle of tile `(col, row)` in a page of `width × height` pixels.
pub fn tile_rect(width: u32, height: u32, col: u32, row: u32) -> RectPx {
    let (cols, rows) = grid(width, height);
    let (x, w) = split(width, cols, col.min(cols - 1));
    let (y, h) = split(height, rows, row.min(rows - 1));
    RectPx::new(x, y, w, h)
}

/// Identifies one rendered tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    /// Document epoch: changes on every open and relayout.
    pub epoch: u64,
    pub page: u32,
    /// Size of the whole displayed page, in physical pixels.
    pub width: u32,
    pub height: u32,
    pub col: u32,
    pub row: u32,
    pub filter: PageFilter,
}

impl TileKey {
    pub fn rect(&self) -> RectPx {
        tile_rect(self.width, self.height, self.col, self.row)
    }

    /// Memory taken by the RGBA pixels of this tile.
    pub fn bytes(&self) -> usize {
        self.rect().area() as usize * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random sizes, from tiny to huge.
    fn sizes() -> impl Iterator<Item = (u32, u32)> {
        let mut state = 0x2545_f491_u64;
        (0..400).map(move |_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let w = 1 + (state % 9000) as u32;
            let h = 1 + ((state >> 20) % 40000) as u32;
            (w, h)
        })
    }

    #[test]
    fn tiles_cover_the_page_exactly() {
        for (w, h) in sizes().chain([(1, 1), (1536, 1024), (1537, 1025), (3072, 2048)]) {
            let (cols, rows) = grid(w, h);
            let mut area = 0u64;
            for r in 0..rows {
                let mut x_end = 0;
                for c in 0..cols {
                    let t = tile_rect(w, h, c, r);
                    assert_eq!(t.x, x_end, "gap or overlap in x for {w}x{h}");
                    assert!(t.width <= TILE_MAX_WIDTH && t.height <= TILE_MAX_HEIGHT);
                    assert!(t.width > 0 && t.height > 0);
                    x_end = t.right();
                    area += t.area();
                    if c == 0 && r > 0 {
                        assert_eq!(t.y, tile_rect(w, h, 0, r - 1).bottom());
                    }
                }
                assert_eq!(x_end, w);
            }
            assert_eq!(tile_rect(w, h, 0, rows - 1).bottom(), h);
            assert_eq!(area, u64::from(w) * u64::from(h));
        }
    }
}
