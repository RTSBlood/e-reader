//! Sizes, rectangles and unit conversions.

/// Size of a page in document units (points for PDF, pixels for images).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
    /// `false` while the size is only an estimate.
    pub exact: bool,
}

impl PageSize {
    pub const fn new(width: f32, height: f32, exact: bool) -> Self {
        PageSize {
            width,
            height,
            exact,
        }
    }

    /// Height divided by width; 1.0 for degenerate sizes.
    pub fn aspect(&self) -> f64 {
        if self.width > 0.0 && self.height > 0.0 {
            f64::from(self.height) / f64::from(self.width)
        } else {
            1.0
        }
    }

    /// Replaces zero, negative or non-finite dimensions by 1.
    pub fn sanitized(self) -> Self {
        let fix = |v: f32| if v.is_finite() && v > 0.0 { v } else { 1.0 };
        PageSize {
            width: fix(self.width),
            height: fix(self.height),
            exact: self.exact,
        }
    }
}

/// Rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RectPx {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl RectPx {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        RectPx {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> u32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> u32 {
        self.y + self.height
    }

    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// Rectangle in normalized page coordinates: (0, 0) is the top-left corner
/// of the page and (1, 1) the bottom-right one.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectNorm {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Rectangle with signed `f64` coordinates, used by layouts.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl RectF {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        RectF {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    pub fn intersects(&self, other: &RectF) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub fn translate(&self, dx: f64, dy: f64) -> RectF {
        RectF {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }
}
