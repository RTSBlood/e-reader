//! Helpers shared by the integration tests.

use e_reader_core::document::Bitmap;
use e_reader_core::geometry::RectPx;

/// Every pixel of `tile` equals the pixel of `whole` under it, within `tolerance`.
pub fn assert_same_region(whole: &Bitmap, tile: &Bitmap, rect: RectPx, tolerance: u8) {
    assert_eq!((tile.width, tile.height), (rect.width, rect.height));
    let mut worst = 0;
    for y in 0..rect.height {
        for x in 0..rect.width {
            let t = ((y * rect.width + x) * 4) as usize;
            let w = (((rect.y + y) * whole.width + rect.x + x) * 4) as usize;
            for c in 0..3 {
                worst = worst.max(tile.pixels[t + c].abs_diff(whole.pixels[w + c]));
            }
        }
    }
    assert!(
        worst <= tolerance,
        "tile {rect:?} differs by {worst} levels"
    );
}
