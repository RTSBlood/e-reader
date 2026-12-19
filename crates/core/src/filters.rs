//! Color filters applied to rendered PDF pages to match the reading theme.

/// Filter applied to a rendered page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PageFilter {
    #[default]
    None,
    /// Multiplies every channel by the sepia paper tone.
    Sepia,
    /// Inverts lightness while keeping hues (dark theme).
    Invert,
}

const SEPIA: [u16; 3] = [251, 240, 217];

/// Applies `filter` in place to opaque RGBA pixels.
pub fn apply(filter: PageFilter, rgba: &mut [u8]) {
    match filter {
        PageFilter::None => {}
        PageFilter::Sepia => {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                for (channel, tone) in pixel.iter_mut().zip(SEPIA) {
                    *channel = ((u16::from(*channel) * tone + 127) / 255) as u8;
                }
            }
        }
        PageFilter::Invert => {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
                // c' = c + 255 - max - min keeps the hue and flips the lightness.
                let shift = 255 - i16::from(r.max(g).max(b)) - i16::from(r.min(g).min(b));
                for channel in &mut pixel[..3] {
                    *channel = (i16::from(*channel) + shift).clamp(0, 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(filter: PageFilter, rgb: [u8; 3]) -> [u8; 3] {
        let mut px = [rgb[0], rgb[1], rgb[2], 255];
        apply(filter, &mut px);
        assert_eq!(px[3], 255);
        [px[0], px[1], px[2]]
    }

    #[test]
    fn invert_flips_lightness_and_keeps_hue() {
        assert_eq!(one(PageFilter::Invert, [255, 255, 255]), [0, 0, 0]);
        assert_eq!(one(PageFilter::Invert, [0, 0, 0]), [255, 255, 255]);
        assert_eq!(one(PageFilter::Invert, [255, 0, 0]), [255, 0, 0]);
        assert_eq!(one(PageFilter::Invert, [200, 100, 50]), [205, 105, 55]);
    }

    #[test]
    fn sepia_tints_white_and_keeps_black() {
        assert_eq!(one(PageFilter::Sepia, [255, 255, 255]), [251, 240, 217]);
        assert_eq!(one(PageFilter::Sepia, [0, 0, 0]), [0, 0, 0]);
    }
}
