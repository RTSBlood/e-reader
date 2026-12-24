//! Positions in a document that survive any change of layout.

use serde::{Deserialize, Serialize};

/// A reading position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Anchor {
    /// PDF and images: page, and fraction of its height at the top edge of the view.
    Fixed { page: u32, frac: f32 },
    /// EPUB: chapter, and position in characters in its text.
    Reflow { section: u32, offset: u32 },
}

impl Default for Anchor {
    fn default() -> Self {
        Anchor::Fixed { page: 0, frac: 0.0 }
    }
}

impl Anchor {
    /// Same anchor with the fraction kept in `[0, 1]` and finite.
    pub fn sanitized(self) -> Self {
        match self {
            Anchor::Fixed { page, frac } => {
                let frac = if frac.is_finite() {
                    frac.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                Anchor::Fixed { page, frac }
            }
            reflow => reflow,
        }
    }
}

/// Where the pages of a reflowable document start: converts between page
/// positions and [`Anchor::Reflow`] positions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReflowMap {
    /// Chapter and first character of each page, in order.
    pub starts: Vec<(u32, u32)>,
    /// Characters of each chapter.
    pub lengths: Vec<u32>,
    /// Scroll mode, where a page is a whole chapter: for each page, the
    /// first character of its blocks and the fraction of its height where
    /// they start. Characters alone would not tell: a picture takes none.
    pub stops: Vec<Vec<(u32, f32)>>,
}

impl ReflowMap {
    /// Page showing character `offset` of chapter `section`.
    pub fn page_of(&self, section: u32, offset: u32) -> usize {
        self.starts
            .partition_point(|&s| s <= (section, offset))
            .saturating_sub(1)
    }

    /// First character after the page, or the end of its chapter.
    fn page_end(&self, page: usize) -> u32 {
        let (section, start) = self.starts[page];
        match self.starts.get(page + 1) {
            Some(&(next_section, next)) if next_section == section => next,
            _ => self
                .lengths
                .get(section as usize)
                .copied()
                .unwrap_or(start)
                .max(start),
        }
    }

    /// The part of the page around a position, as (first character, top) and
    /// (last character, bottom): between two blocks of a chapter when they
    /// are known, the whole page otherwise.
    fn span(&self, page: usize, before: impl Fn(&(u32, f32)) -> bool) -> [(u32, f32); 2] {
        let end = (self.page_end(page), 1.0);
        match self.stops.get(page) {
            Some(stops) if !stops.is_empty() => {
                let next = stops.partition_point(before).max(1);
                [stops[next - 1], stops.get(next).copied().unwrap_or(end)]
            }
            _ => [(self.starts[page].1, 0.0), end],
        }
    }

    /// Reflow position at fraction `frac` of the page.
    pub fn to_reflow(&self, page: usize, frac: f32) -> Anchor {
        let Some(&(section, _)) = self.starts.get(page) else {
            return Anchor::Reflow {
                section: 0,
                offset: 0,
            };
        };
        let frac = frac.clamp(0.0, 1.0);
        let [(first, top), (last, bottom)] = self.span(page, |stop| stop.1 <= frac);
        let within = ((frac - top) / (bottom - top).max(f32::EPSILON)).clamp(0.0, 1.0);
        let chars = f64::from(last.saturating_sub(first));
        Anchor::Reflow {
            section,
            offset: first + (chars * f64::from(within)) as u32,
        }
    }

    /// Page and fraction of a position; a fixed one passes through.
    pub fn to_fixed(&self, anchor: Anchor) -> (usize, f32) {
        match anchor {
            Anchor::Reflow { section, offset } if !self.starts.is_empty() => {
                let page = self.page_of(section, offset);
                let [(first, top), (last, bottom)] = self.span(page, |stop| stop.0 <= offset);
                let chars = last.saturating_sub(first).max(1) as f32;
                let within = (offset.saturating_sub(first) as f32 / chars).clamp(0.0, 1.0);
                (page, (top + (bottom - top) * within).clamp(0.0, 1.0))
            }
            Anchor::Fixed { page, frac } => (page as usize, frac),
            Anchor::Reflow { .. } => (0, 0.0),
        }
    }

    /// Characters before the position over all characters of the book.
    pub fn progress(&self, anchor: Anchor) -> f32 {
        let Anchor::Reflow { section, offset } = anchor else {
            return 0.0;
        };
        let total: u64 = self.lengths.iter().map(|&l| u64::from(l)).sum();
        let before: u64 = self
            .lengths
            .iter()
            .take(section as usize)
            .map(|&l| u64::from(l))
            .sum::<u64>()
            + u64::from(offset);
        if total == 0 {
            0.0
        } else {
            (before as f64 / total as f64).clamp(0.0, 1.0) as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_with_a_kind_tag() {
        let json = serde_json::to_string(&Anchor::Fixed { page: 3, frac: 0.5 }).unwrap();
        assert_eq!(json, r#"{"kind":"fixed","page":3,"frac":0.5}"#);
        let back: Anchor =
            serde_json::from_str(r#"{"kind":"reflow","section":2,"offset":40}"#).unwrap();
        assert_eq!(
            back,
            Anchor::Reflow {
                section: 2,
                offset: 40
            }
        );
    }

    #[test]
    fn converts_reflow_positions() {
        let map = ReflowMap {
            starts: vec![(0, 0), (0, 100), (1, 0), (1, 50)],
            lengths: vec![150, 80],
            stops: Vec::new(),
        };
        assert_eq!(map.page_of(0, 99), 0);
        assert_eq!(map.page_of(0, 100), 1);
        assert_eq!(map.page_of(1, 79), 3);
        assert_eq!(
            map.to_fixed(Anchor::Reflow {
                section: 0,
                offset: 125
            }),
            (1, 0.5)
        );
        assert_eq!(
            map.to_reflow(1, 0.5),
            Anchor::Reflow {
                section: 0,
                offset: 125
            }
        );
        assert_eq!(
            map.to_reflow(3, 1.0),
            Anchor::Reflow {
                section: 1,
                offset: 80
            }
        );
        assert!(
            (map.progress(Anchor::Reflow {
                section: 1,
                offset: 0
            }) - 150.0 / 230.0)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn follows_the_blocks_of_a_scrolled_chapter() {
        // A chapter that opens with a picture over 60 % of its height.
        let map = ReflowMap {
            starts: vec![(0, 0)],
            lengths: vec![1000],
            stops: vec![vec![(0, 0.0), (1, 0.6), (501, 0.8)]],
        };
        let at = |offset| Anchor::Reflow { section: 0, offset };
        for (offset, frac) in [(0, 0.0), (1, 0.6), (251, 0.7), (501, 0.8), (1000, 1.0)] {
            let (page, got) = map.to_fixed(at(offset));
            assert_eq!(page, 0);
            assert!((got - frac).abs() < 1e-5, "{offset}: {got}");
            let Anchor::Reflow { offset: back, .. } = map.to_reflow(0, got) else {
                panic!()
            };
            assert!(back.abs_diff(offset) <= 1, "{offset} came back as {back}");
        }
        assert_eq!(map.to_reflow(0, 0.3), at(0));
    }

    #[test]
    fn sanitizes_fraction() {
        assert_eq!(
            Anchor::Fixed {
                page: 1,
                frac: f32::NAN
            }
            .sanitized(),
            Anchor::Fixed { page: 1, frac: 0.0 }
        );
        assert_eq!(
            Anchor::Fixed { page: 1, frac: 7.0 }.sanitized(),
            Anchor::Fixed { page: 1, frac: 1.0 }
        );
    }
}
