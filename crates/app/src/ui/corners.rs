//! Rounded corners for the page area.
//!
//! CEF Views has no way to clip a view to rounded corners, and a browser view is a
//! native surface that the UI page cannot paint over. Each page corner is therefore
//! covered by one small overlay showing an image in the window background colour, opaque
//! outside the curve and transparent inside it, with anti-aliased coverage along the edge.
//!
//! Overlays must stay few: Chromium hit-tests the whole view tree once per overlay for
//! every pointer motion event, and on Wayland every motion event is delivered (X11
//! coalesces them). Masks built from one overlay per pixel row (about 130 for two pages)
//! saturated the browser's UI thread while the pointer moved.
//!
//! A page sits in a frame one edge wide, drawn in the theme's hairline, so that the page
//! stays apart from the window around it even where its own background has the window's
//! colour. A framed mask also draws the frame's rounded edge.

/// One corner of the page area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A page's place in the window, in DIP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Top-left point of the mask of `size` that rounds `corner` of `page`: the mask lies
/// inside the page, flush with both edges that meet at the corner.
pub fn mask_origin(corner: Corner, page: Area, size: i32) -> (i32, i32) {
    let right = page.x + page.width - size;
    let bottom = page.y + page.height - size;
    match corner {
        Corner::TopLeft => (page.x, page.y),
        Corner::TopRight => (right, page.y),
        Corner::BottomLeft => (page.x, bottom),
        Corner::BottomRight => (right, bottom),
    }
}

/// Samples per pixel edge when measuring how much of a pixel lies outside the curve.
const SAMPLES: usize = 4;

/// Pixels of the mask for `corner` of a page in a frame `edge` pixels wide, in
/// non-premultiplied RGBA order: a square of `size` pixels, flush with the frame's outer
/// edges, whose outer curve is a circle of radius `size` and inner curve one of radius
/// `size - edge`, both centred on the square's inner corner. Outside the outer curve the
/// pixels are `ground`, between the curves `edge_color` (both ARGB, the alpha ignored);
/// each pixel's alpha is the share of it outside the inner curve, so the page shows
/// through inside it, and its colour the two colours in proportion to their shares
/// (measured on a 4x4 grid of sample points). With `edge` 0 there is no frame:
///
/// ```text
/// size 2, edge 0, top-left -> alpha 159 16
///                                   16   0
/// ```
pub fn framed_mask_pixels(
    size: usize,
    edge: usize,
    corner: Corner,
    ground: u32,
    edge_color: u32,
) -> Vec<u8> {
    let [_, gr, gg, gb] = ground.to_be_bytes();
    let [_, er, eg, eb] = edge_color.to_be_bytes();
    let radius = size as f64;
    let inner = radius - edge.min(size) as f64;
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            // Mirror into the top-left corner, whose circle is centred at (size, size).
            let (cx, cy) = match corner {
                Corner::TopLeft => (x, y),
                Corner::TopRight => (size - 1 - x, y),
                Corner::BottomLeft => (x, size - 1 - y),
                Corner::BottomRight => (size - 1 - x, size - 1 - y),
            };
            let (mut outside, mut on_edge) = (0u32, 0u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = cx as f64 + (sx as f64 + 0.5) / SAMPLES as f64;
                    let py = cy as f64 + (sy as f64 + 0.5) / SAMPLES as f64;
                    let (dx, dy) = (radius - px, radius - py);
                    let distance = dx * dx + dy * dy;
                    if distance > radius * radius {
                        outside += 1;
                    } else if distance > inner * inner {
                        on_edge += 1;
                    }
                }
            }
            let covered = outside + on_edge;
            // Each channel is a weighted mean of two u8 values, so it fits in u8.
            let channel = |g: u8, e: u8| {
                if covered == 0 {
                    g
                } else {
                    ((f64::from(g) * f64::from(outside) + f64::from(e) * f64::from(on_edge))
                        / f64::from(covered))
                    .round() as u8
                }
            };
            // At most SAMPLES^2 = 16 samples, so the rounded alpha fits in u8.
            let alpha = (f64::from(covered) * 255.0 / (SAMPLES * SAMPLES) as f64).round() as u8;
            pixels.extend_from_slice(&[channel(gr, er), channel(gg, eg), channel(gb, eb), alpha]);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mask of a page without a frame.
    fn mask_pixels(size: usize, corner: Corner, color: u32) -> Vec<u8> {
        framed_mask_pixels(size, 0, corner, color, color)
    }

    fn alphas(pixels: &[u8]) -> Vec<u8> {
        pixels.chunks(4).map(|p| p[3]).collect()
    }

    /// The RGBA of the pixel at (`x`, `y`) of a square mask `size` wide.
    fn pixel(pixels: &[u8], size: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * size + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    const GROUND: u32 = 0xFF10_2030;
    const EDGE: u32 = 0xFFA0_B0C0;

    #[test]
    fn without_a_frame_the_edge_colour_is_never_drawn() {
        for corner in [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ] {
            let pixels = framed_mask_pixels(10, 0, corner, GROUND, EDGE);
            assert!(
                pixels.chunks(4).all(|p| p[..3] == [0x10, 0x20, 0x30]),
                "{corner:?}"
            );
        }
    }

    #[test]
    fn a_framed_mask_draws_the_edge_between_the_ground_and_the_page() {
        // Size 11 with an edge of 1: the outer circle has radius 11 and the inner one
        // radius 10, both centred on (11, 11), the top-left mask's inner corner.
        let pixels = framed_mask_pixels(11, 1, Corner::TopLeft, GROUND, EDGE);
        // Along the top edge, at x 10, every sample lies 10 to 11 from the centre
        // (dx under 1, dy over 10): the edge colour, fully opaque.
        assert_eq!(pixel(&pixels, 11, 10, 0), [0xA0, 0xB0, 0xC0, 255]);
        // The same along the left edge.
        assert_eq!(pixel(&pixels, 11, 0, 10), [0xA0, 0xB0, 0xC0, 255]);
        // The outermost corner pixel is farther than 11 from the centre: ground.
        assert_eq!(pixel(&pixels, 11, 0, 0), [0x10, 0x20, 0x30, 255]);
        // Next to the inner corner every sample is within 10: the page shows through.
        assert_eq!(pixel(&pixels, 11, 10, 10)[3], 0);
    }

    #[test]
    fn framed_masks_mirror_into_each_corner() {
        let top_left = framed_mask_pixels(11, 1, Corner::TopLeft, GROUND, EDGE);
        for (corner, at) in [
            (Corner::TopRight, (0, 10)),
            (Corner::BottomLeft, (10, 0)),
            (Corner::BottomRight, (0, 0)),
        ] {
            let pixels = framed_mask_pixels(11, 1, corner, GROUND, EDGE);
            // The pixel next to each mask's inner corner is clear, as in the top-left one.
            assert_eq!(pixel(&pixels, 11, at.0, at.1)[3], 0, "{corner:?}");
            // The outermost corner pixel is ground.
            let (ox, oy) = (10 - at.0, 10 - at.1);
            assert_eq!(
                pixel(&pixels, 11, ox, oy),
                pixel(&top_left, 11, 0, 0),
                "{corner:?}"
            );
        }
    }

    #[test]
    fn masks_sit_flush_in_the_corners_of_the_page() {
        // A page below a 48 DIP top bar, right of a 248 DIP sidebar: x 248, y 48,
        // 1024 x 744, so its right edge is at 1272 and its bottom edge at 792.
        let page = Area {
            x: 248,
            y: 48,
            width: 1024,
            height: 744,
        };
        assert_eq!(mask_origin(Corner::TopLeft, page, 10), (248, 48));
        assert_eq!(mask_origin(Corner::TopRight, page, 10), (1262, 48));
        assert_eq!(mask_origin(Corner::BottomLeft, page, 10), (248, 782));
        assert_eq!(mask_origin(Corner::BottomRight, page, 10), (1262, 782));
        // With the sidebar on the right the page starts at the window's margin.
        let page = Area {
            x: 8,
            y: 8,
            width: 1016,
            height: 784,
        };
        assert_eq!(mask_origin(Corner::TopLeft, page, 10), (8, 8));
        assert_eq!(mask_origin(Corner::BottomRight, page, 10), (1014, 782));
    }

    #[test]
    fn zero_size_means_no_pixels() {
        assert!(mask_pixels(0, Corner::TopLeft, 0xFF00_0000).is_empty());
    }

    #[test]
    fn small_mask_matches_hand_computed_coverage() {
        // size 2, circle centred at (2, 2) with radius 2 (r^2 = 4). Sample offsets
        // inside a pixel: 0.125, 0.375, 0.625, 0.875.
        // Pixel (0, 0): distances to the centre per axis 1.875, 1.625, 1.375, 1.125,
        // squared 3.516, 2.641, 1.891, 1.266; pairs summing above 4: 4 + 3 + 2 + 1 = 10
        // of 16 -> 255 * 10 / 16 = 159.4 -> 159.
        // Pixel (1, 0): x distances 0.875 .. 0.125 (squared at most 0.766); only
        // 3.516 + 0.766 exceeds 4 -> 1 of 16 -> 15.9 -> 16. Pixel (0, 1) mirrors it.
        // Pixel (1, 1): at most 0.766 + 0.766 < 4 -> 0.
        assert_eq!(
            alphas(&mask_pixels(2, Corner::TopLeft, 0xFF00_0000)),
            vec![159, 16, 16, 0]
        );
        assert_eq!(
            alphas(&mask_pixels(2, Corner::TopRight, 0xFF00_0000)),
            vec![16, 159, 0, 16]
        );
        assert_eq!(
            alphas(&mask_pixels(2, Corner::BottomLeft, 0xFF00_0000)),
            vec![16, 0, 159, 16]
        );
        assert_eq!(
            alphas(&mask_pixels(2, Corner::BottomRight, 0xFF00_0000)),
            vec![0, 16, 16, 159]
        );
    }

    #[test]
    fn every_pixel_carries_the_colour_in_rgba_order() {
        let pixels = mask_pixels(10, Corner::BottomRight, 0x801C_2C3E);
        assert_eq!(pixels.len(), 10 * 10 * 4);
        assert!(pixels.chunks(4).all(|p| p[..3] == [0x1C, 0x2C, 0x3E]));
    }

    #[test]
    fn coverage_falls_from_the_outer_corner_to_the_inner_one() {
        let size = 10;
        let a = alphas(&mask_pixels(size, Corner::TopLeft, 0xFF00_0000));
        // The outer corner pixel is fully outside the curve, the inner one fully inside.
        assert_eq!(a[0], 255);
        assert_eq!(a[size * size - 1], 0);
        // Along each row and column, coverage never grows towards the inner corner.
        for i in 0..size {
            let row: Vec<u8> = (0..size).map(|x| a[i * size + x]).collect();
            let col: Vec<u8> = (0..size).map(|y| a[y * size + i]).collect();
            assert!(row.windows(2).all(|w| w[0] >= w[1]), "row {i}: {row:?}");
            assert!(col.windows(2).all(|w| w[0] >= w[1]), "column {i}: {col:?}");
        }
    }
}
