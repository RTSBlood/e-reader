//! Drawing a tile of an EPUB page: glyphs rasterized at the scale of the
//! screen, images, rules, in the colors of the reading theme.

use super::layout::Shaped;
use crate::document::Bitmap;
use crate::filters::PageFilter;
use crate::geometry::RectPx;
use cosmic_text::{FontSystem, SwashCache, SwashContent};

/// Paper and ink colors: the filter says which theme the page is drawn in.
pub fn colors(filter: PageFilter) -> ([u8; 3], [u8; 3]) {
    match filter {
        PageFilter::None => ([0xFF, 0xFF, 0xFF], [0x1C, 0x1B, 0x19]),
        PageFilter::Sepia => ([0xF4, 0xEC, 0xD8], [0x4A, 0x3B, 0x2A]),
        PageFilter::Invert => ([0x16, 0x16, 0x16], [0xD0, 0xCC, 0xC4]),
    }
}

/// A tile being drawn: `scale` physical pixels per logical pixel, `rect`
/// the region of the page it covers.
pub struct Canvas {
    pub bitmap: Bitmap,
    pub rect: RectPx,
    pub scale: f32,
    pub ink: [u8; 3],
}

impl Canvas {
    pub fn new(rect: RectPx, scale: f32, filter: PageFilter) -> Canvas {
        let (paper, ink) = colors(filter);
        let pixels = paper
            .iter()
            .copied()
            .chain([255])
            .cycle()
            .take(rect.area() as usize * 4)
            .collect();
        Canvas {
            bitmap: Bitmap {
                width: rect.width,
                height: rect.height,
                pixels,
            },
            rect,
            scale,
            ink,
        }
    }

    /// Blends `color` with coverage `alpha` at page pixel (x, y).
    fn blend(&mut self, x: i32, y: i32, color: [u8; 3], alpha: u8) {
        let (tx, ty) = (x - self.rect.x as i32, y - self.rect.y as i32);
        if alpha == 0
            || tx < 0
            || ty < 0
            || tx >= self.rect.width as i32
            || ty >= self.rect.height as i32
        {
            return;
        }
        let i = ((ty as u32 * self.rect.width + tx as u32) * 4) as usize;
        let a = u16::from(alpha);
        for c in 0..3 {
            let under = u16::from(self.bitmap.pixels[i + c]);
            self.bitmap.pixels[i + c] =
                ((u16::from(color[c]) * a + under * (255 - a) + 127) / 255) as u8;
        }
    }

    /// Fills a rectangle given in logical pixels.
    pub fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 3]) {
        let s = self.scale;
        let (x0, y0) = ((x * s).round() as i32, (y * s).round() as i32);
        let (x1, y1) = (((x + w) * s).round() as i32, ((y + h) * s).round() as i32);
        for py in y0.max(self.rect.y as i32)..y1.min(self.rect.bottom() as i32) {
            for px in x0.max(self.rect.x as i32)..x1.min(self.rect.right() as i32) {
                self.blend(px, py, color, 255);
            }
        }
    }

    /// Draws an RGBA image (already at its displayed size in physical pixels) at a logical position.
    pub fn image(&mut self, x: f32, y: f32, width: u32, height: u32, rgba: &[u8]) {
        let (x0, y0) = (
            (x * self.scale).round() as i32,
            (y * self.scale).round() as i32,
        );
        // Only the part of the image that the tile shows.
        let within = |origin: i32, tile: u32, tile_size: u32, size: u32| {
            let start = (tile as i32 - origin).clamp(0, size as i32) as u32;
            let end = ((tile + tile_size) as i32 - origin).clamp(0, size as i32) as u32;
            start..end
        };
        for py in within(y0, self.rect.y, self.rect.height, height) {
            for px in within(x0, self.rect.x, self.rect.width, width) {
                let i = ((py * width + px) * 4) as usize;
                let color = [rgba[i], rgba[i + 1], rgba[i + 2]];
                self.blend(x0 + px as i32, y0 + py as i32, color, rgba[i + 3]);
            }
        }
    }

    /// Draws the lines `lines` of a typeset block whose top is at `origin`.
    pub fn text(
        &mut self,
        fonts: &mut FontSystem,
        cache: &mut SwashCache,
        shaped: &Shaped,
        origin: (f32, f32),
        lines: std::ops::Range<usize>,
    ) {
        let (x, y) = origin;
        let (first, count) = (lines.start, lines.len());
        let Some(buffer) = &shaped.buffer else { return };
        let s = self.scale;
        let (left, top) = (self.rect.x as f32, self.rect.y as f32);
        let (right, bottom) = (self.rect.right() as f32, self.rect.bottom() as f32);
        for run in buffer.layout_runs().skip(first).take(count) {
            let line_top = (y + run.line_top) * s;
            if line_top > bottom || line_top + run.line_height * s < top {
                continue;
            }
            for glyph in run.glyphs {
                let gx = (x + glyph.x) * s;
                if gx > right + 4.0 * s * glyph.font_size
                    || gx + glyph.w * s < left - 4.0 * s * glyph.font_size
                {
                    continue;
                }
                let physical = glyph.physical(((x * s).round(), ((y + run.line_y) * s).round()), s);
                let Some(image) = cache.get_image(fonts, physical.cache_key).as_ref() else {
                    continue;
                };
                let p = image.placement;
                let (ox, oy) = (physical.x + p.left, physical.y - p.top);
                let ink = self.ink;
                match image.content {
                    SwashContent::Mask => {
                        for row in 0..p.height {
                            for col in 0..p.width {
                                let alpha = image.data[(row * p.width + col) as usize];
                                self.blend(ox + col as i32, oy + row as i32, ink, alpha);
                            }
                        }
                    }
                    SwashContent::Color => {
                        for row in 0..p.height {
                            for col in 0..p.width {
                                let i = ((row * p.width + col) * 4) as usize;
                                let color = [image.data[i], image.data[i + 1], image.data[i + 2]];
                                self.blend(
                                    ox + col as i32,
                                    oy + row as i32,
                                    color,
                                    image.data[i + 3],
                                );
                            }
                        }
                    }
                    SwashContent::SubpixelMask => {}
                }
            }
        }
    }
}
