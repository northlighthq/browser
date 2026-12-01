//! The application icon: an empty rounded square, drawn in code until the browser has a
//! real logo.

/// Edge length of the generated icon, in pixels.
pub const SIZE: usize = 64;

/// RGBA pixels (row-major, `SIZE * SIZE * 4` bytes, straight alpha) of an empty square
/// outline: a light border `stroke` pixels wide inside a transparent margin, with
/// rounded corners of `radius` pixels.
pub fn empty_square(stroke: usize, margin: usize, radius: usize) -> Vec<u8> {
    const COLOR: [u8; 3] = [0xE8, 0xE8, 0xEA];
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    let lo = margin as f64;
    let hi = (SIZE - margin) as f64;
    let r = radius as f64;
    let inner_r = (r - stroke as f64).max(0.0);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            let outer = rounded_rect_distance(px, py, lo, hi, r);
            let inner =
                rounded_rect_distance(px, py, lo + stroke as f64, hi - stroke as f64, inner_r);
            // Inside the outer edge and outside the inner one, with a 1 px soft edge.
            let coverage = (0.5 - outer).clamp(0.0, 1.0) * (0.5 + inner).clamp(0.0, 1.0);
            let i = (y * SIZE + x) * 4;
            pixels[i..i + 3].copy_from_slice(&COLOR);
            // Coverage is in [0, 1], so the product fits in u8.
            pixels[i + 3] = (coverage * 255.0).round() as u8;
        }
    }
    pixels
}

/// Signed distance from `(x, y)` to a square from `lo` to `hi` on both axes with corner
/// radius `r`: negative inside, positive outside.
fn rounded_rect_distance(x: f64, y: f64, lo: f64, hi: f64, r: f64) -> f64 {
    let center = (lo + hi) / 2.0;
    let half = (hi - lo) / 2.0 - r;
    let dx = (x - center).abs() - half;
    let dy = (y - center).abs() - half;
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(pixels: &[u8], x: usize, y: usize) -> u8 {
        pixels[(y * SIZE + x) * 4 + 3]
    }

    #[test]
    fn has_the_expected_size() {
        assert_eq!(empty_square(4, 6, 12).len(), SIZE * SIZE * 4);
    }

    #[test]
    fn border_is_drawn_and_middle_and_margin_are_empty() {
        let p = empty_square(4, 6, 12);
        // Middle of the left border (x from 6 to 10).
        assert_eq!(alpha(&p, 8, SIZE / 2), 255);
        // Centre of the square stays empty.
        assert_eq!(alpha(&p, SIZE / 2, SIZE / 2), 0);
        // The margin and the cut-off corner stay empty.
        assert_eq!(alpha(&p, 2, SIZE / 2), 0);
        assert_eq!(alpha(&p, 6, 6), 0);
    }

    #[test]
    fn is_symmetric() {
        let p = empty_square(4, 6, 12);
        for y in 0..SIZE {
            for x in 0..SIZE {
                assert_eq!(alpha(&p, x, y), alpha(&p, SIZE - 1 - x, y), "({x}, {y})");
                assert_eq!(alpha(&p, x, y), alpha(&p, x, SIZE - 1 - y), "({x}, {y})");
            }
        }
    }
}
