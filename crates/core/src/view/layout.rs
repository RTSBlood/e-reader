//! Page geometry in physical pixels.
//!
//! Scroll mode stacks every page at the same width; paged mode fits one page
//! in the viewport. Positions are `f64`; sizes are whole pixels.

use crate::geometry::PageSize;
use crate::settings::Fit;
use std::ops::Range;

/// The pages of scroll mode, stacked vertically.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stack {
    /// Displayed width of every page.
    pub width: u32,
    pub heights: Vec<u32>,
    /// Top of each page.
    pub tops: Vec<f64>,
    pub gap: u32,
    /// Height of the whole stack.
    pub total: f64,
}

impl Stack {
    pub fn new(sizes: &[PageSize], content_width: f64, zoom: f64, gap: u32) -> Stack {
        let width = (content_width * zoom).round().max(1.0) as u32;
        let mut heights = Vec::with_capacity(sizes.len());
        let mut tops = Vec::with_capacity(sizes.len());
        let mut y = 0.0;
        for size in sizes {
            let h = (f64::from(width) * size.sanitized().aspect())
                .round()
                .max(1.0) as u32;
            tops.push(y);
            heights.push(h);
            y += f64::from(h) + f64::from(gap);
        }
        let total = if sizes.is_empty() {
            0.0
        } else {
            y - f64::from(gap)
        };
        Stack {
            width,
            heights,
            tops,
            gap,
            total,
        }
    }

    pub fn len(&self) -> usize {
        self.tops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tops.is_empty()
    }

    /// Page whose box (including the gap below it) contains `y`.
    pub fn page_at(&self, y: f64) -> usize {
        self.tops.partition_point(|&top| top <= y).saturating_sub(1)
    }

    /// Pages that intersect `[y0, y1)`.
    pub fn visible(&self, y0: f64, y1: f64) -> Range<usize> {
        if self.is_empty() || y1 <= y0 {
            return 0..0;
        }
        let first = self.page_at(y0);
        let first = if y0 >= self.tops[first] + f64::from(self.heights[first]) {
            first + 1
        } else {
            first
        };
        let end = self.tops.partition_point(|&top| top < y1);
        first.min(end)..end
    }

    /// Page at offset `y` and the fraction of its height there.
    pub fn anchor_at(&self, y: f64) -> (usize, f32) {
        if self.is_empty() {
            return (0, 0.0);
        }
        let page = self.page_at(y);
        let frac = (y - self.tops[page]) / f64::from(self.heights[page]);
        (page, frac.clamp(0.0, 1.0) as f32)
    }

    /// Offset of the point at fraction `frac` of page `page`.
    pub fn offset_of(&self, page: usize, frac: f32) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        let page = page.min(self.len() - 1);
        self.tops[page] + f64::from(frac.clamp(0.0, 1.0)) * f64::from(self.heights[page])
    }
}

/// Displayed size of one page in paged mode.
pub fn paged_size(size: PageSize, viewport: (u32, u32), fit: Fit, zoom: f64) -> (u32, u32) {
    let size = size.sanitized();
    let (pw, ph) = (f64::from(size.width), f64::from(size.height));
    let (vw, vh) = (f64::from(viewport.0.max(1)), f64::from(viewport.1.max(1)));
    let scale = match fit {
        Fit::Page => (vw / pw).min(vh / ph),
        Fit::Width => vw / pw,
    };
    let w = (pw * scale * zoom).round().max(1.0) as u32;
    let h = (ph * scale * zoom).round().max(1.0) as u32;
    (w, h)
}

/// Position of content of `length` in a viewport of `view`: centered when
/// smaller, otherwise scrolled by `pan` (clamped to `[0, length - view]`).
/// Returns the (rounded) position and the clamped pan.
pub fn place(length: u32, view: u32, pan: f64) -> (f64, f64) {
    if length <= view {
        (f64::from((view - length) / 2), 0.0)
    } else {
        let pan = pan.clamp(0.0, f64::from(length - view));
        (-pan.round(), pan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(list: &[(f32, f32)]) -> Vec<PageSize> {
        list.iter()
            .map(|&(w, h)| PageSize::new(w, h, true))
            .collect()
    }

    #[test]
    fn stacks_pages_with_gaps_and_mixed_sizes() {
        let stack = Stack::new(
            &sizes(&[(100.0, 200.0), (200.0, 100.0), (100.0, 100.0)]),
            500.0,
            1.0,
            10,
        );
        assert_eq!(stack.width, 500);
        assert_eq!(stack.heights, vec![1000, 250, 500]);
        assert_eq!(stack.tops, vec![0.0, 1010.0, 1270.0]);
        assert_eq!(stack.total, 1770.0);
        let zoomed = Stack::new(&sizes(&[(100.0, 200.0)]), 500.0, 2.0, 10);
        assert_eq!((zoomed.width, zoomed.heights[0]), (1000, 2000));
    }

    #[test]
    fn finds_pages_and_visible_ranges() {
        let stack = Stack::new(&sizes(&[(1.0, 1.0); 5]), 100.0, 1.0, 10);
        assert_eq!(stack.page_at(0.0), 0);
        assert_eq!(stack.page_at(105.0), 0); // in the gap below page 0
        assert_eq!(stack.page_at(110.0), 1);
        assert_eq!(stack.page_at(1e9), 4);
        assert_eq!(stack.page_at(-5.0), 0);
        assert_eq!(stack.visible(0.0, 100.0), 0..1);
        assert_eq!(stack.visible(105.0, 111.0), 1..2);
        assert_eq!(stack.visible(50.0, 250.0), 0..3);
        assert_eq!(stack.visible(5000.0, 6000.0), 5..5);
    }

    #[test]
    fn anchors_round_trip() {
        let stack = Stack::new(&sizes(&[(3.0, 4.0), (4.0, 3.0), (1.0, 9.0)]), 333.0, 1.3, 8);
        for y in [0.0, 17.5, 433.0, 600.0, 901.0] {
            let (page, frac) = stack.anchor_at(y);
            assert!(
                (stack.offset_of(page, frac) - y).abs() < 0.5
                    || y > stack.tops[page] + f64::from(stack.heights[page])
            );
        }
    }

    #[test]
    fn paged_fit_and_placement() {
        let a4 = PageSize::new(595.0, 842.0, true);
        assert_eq!(paged_size(a4, (1000, 800), Fit::Page, 1.0), (565, 800));
        assert_eq!(paged_size(a4, (1000, 800), Fit::Width, 1.0), (1000, 1415));
        assert_eq!(paged_size(a4, (1000, 800), Fit::Page, 2.0), (1131, 1600));
        assert_eq!(place(565, 1000, 99.0), (217.0, 0.0));
        assert_eq!(place(1415, 800, 2000.0), (-615.0, 615.0));
        assert_eq!(place(1415, 800, -3.0), (0.0, 0.0));
    }
}
