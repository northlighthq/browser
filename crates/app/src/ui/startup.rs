//! The startup cover: what the window shows from the moment it appears until the UI page
//! has drawn its first frame.
//!
//! The window appears before the UI page has drawn anything: the sidebar is empty, the
//! first tab paints its default white before its page loads, and the page moves down
//! when the top bar arrives. A cover in the window's ground colour hides all of that,
//! so a fast start shows only the ground and then the finished interface fading in.
//! When the UI page takes longer than `MARK_AFTER`, a small mark fades in on the cover
//! and breathes until the interface is there. The cover is one native overlay (the UI
//! page cannot draw before it has loaded), so this module only decides what it shows
//! at each moment and draws the mark's pixels; `shell::startup_cover` puts them on the
//! window.
//!
//! The cover never waits for anything: it starts lifting as soon as the UI page reports
//! its first frame, whatever the mark is doing. Motion is opacity only (no movement or
//! scaling), and with reduced motion the mark is static and the cover goes at once.

use std::time::Duration;

use theme::{Curve, Rgba};

/// How long the cover shows only the ground: a start that draws within this time never
/// shows the mark.
pub const MARK_AFTER: Duration = Duration::from_millis(150);

/// How long the mark takes to fade in. Long next to a frame, so a mark that shows only
/// for a frame or two before the cover lifts is barely visible rather than a flicker.
const MARK_FADE_IN: Duration = Duration::from_millis(320);

/// One breath of the mark once it is in: its opacity dips to `1 - BREATH_DEPTH` and
/// comes back.
const BREATH: Duration = Duration::from_millis(1800);
const BREATH_DEPTH: f64 = 0.4;

/// How long the cover takes to fade away once the UI page has drawn: the interface
/// fades in from the ground.
pub const LIFT: Duration = Duration::from_millis(140);

/// The opacity curve of the cover's lift: the UI page's `--ease`
/// (`ui/src/styles/tokens.css`), which the interface's own fades use.
const EASE: Curve = Curve([0.2, 0.8, 0.2, 1.0]);

/// The mark's fade in starts slowly (an ease-in-out), so its first frames are faint.
const MARK_EASE: Curve = Curve([0.4, 0.0, 0.2, 1.0]);

/// The mark's side, in DIP.
pub const MARK_SIZE: i32 = 32;

/// The mark's opacity `since` it was due (`MARK_AFTER` after the cover appeared), 0 to
/// 1: a fade in, then slow breaths. With `reduced_motion`, fully shown and still.
///
/// ```text
/// since 0 ms -> 0; 320 ms -> 1; 1220 ms (half a breath later) -> 0.6; 2120 ms -> 1
/// ```
pub fn mark_opacity(since: Duration, reduced_motion: bool) -> f64 {
    if reduced_motion {
        return 1.0;
    }
    if since < MARK_FADE_IN {
        return MARK_EASE.y_at(since.as_secs_f64() / MARK_FADE_IN.as_secs_f64());
    }
    let phase = (since - MARK_FADE_IN).as_secs_f64() / BREATH.as_secs_f64();
    let dip = (1.0 - (std::f64::consts::TAU * phase).cos()) / 2.0;
    1.0 - BREATH_DEPTH * dip
}

/// The cover's opacity `since` it started lifting, 1 to 0; with `reduced_motion` it is
/// gone at once.
pub fn lift_opacity(since: Duration, reduced_motion: bool) -> f64 {
    if reduced_motion {
        return 0.0;
    }
    1.0 - EASE.y_at(since.as_secs_f64() / LIFT.as_secs_f64())
}

/// Whether the cover has finished lifting `since` it started.
pub fn lifted(since: Duration, reduced_motion: bool) -> bool {
    reduced_motion || since >= LIFT
}

/// `colour` with its alpha multiplied by `opacity` (0 to 1), as ARGB for CEF.
pub fn faded_argb(colour: Rgba, opacity: f64) -> u32 {
    let a = (f64::from(colour.a) * opacity.clamp(0.0, 1.0)).round() as u8;
    Rgba { a, ..colour }.argb()
}

/// Samples per pixel edge when measuring how much of a pixel the mark covers.
const SAMPLES: usize = 4;

/// Pixels of the mark, a square of `size` pixels in non-premultiplied RGBA order: a
/// thin ring in `ring` around a small dot in `dot`, anti-aliased (each pixel's alpha is
/// the share of a 4x4 grid of sample points inside the shape). Outside the ring and
/// between the ring and the dot the pixels are transparent.
pub fn mark_pixels(size: usize, ring: Rgba, dot: Rgba) -> Vec<u8> {
    let side = size as f64;
    let centre = side / 2.0;
    // In shares of the side: the ring's outer edge touches the square, its stroke is
    // 2 DIP of 32, and the dot's diameter 8 of 32.
    let outer = side / 2.0;
    let inner = outer - side * 2.0 / 32.0;
    let dot_radius = side * 4.0 / 32.0;
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let (mut in_ring, mut in_dot) = (0, 0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = x as f64 + (sx as f64 + 0.5) / SAMPLES as f64 - centre;
                    let py = y as f64 + (sy as f64 + 0.5) / SAMPLES as f64 - centre;
                    let d = (px * px + py * py).sqrt();
                    if d <= dot_radius {
                        in_dot += 1;
                    } else if d >= inner && d <= outer {
                        in_ring += 1;
                    }
                }
            }
            // The ring and the dot never share a pixel, so one of them colours it.
            let (colour, covered) = if in_dot >= in_ring {
                (dot, in_dot)
            } else {
                (ring, in_ring)
            };
            // At most SAMPLES^2 = 16 samples, so the alpha fits in u8.
            let alpha =
                (f64::from(colour.a) * covered as f64 / (SAMPLES * SAMPLES) as f64).round() as u8;
            pixels.extend_from_slice(&[colour.r, colour.g, colour.b, alpha]);
        }
    }
    pixels
}

/// `pixels` (non-premultiplied RGBA) with every alpha multiplied by `opacity` (0 to 1).
pub fn with_opacity(pixels: &[u8], opacity: f64) -> Vec<u8> {
    let opacity = opacity.clamp(0.0, 1.0);
    let mut out = pixels.to_vec();
    for alpha in out.iter_mut().skip(3).step_by(4) {
        *alpha = (f64::from(*alpha) * opacity).round() as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RING: Rgba = Rgba {
        r: 200,
        g: 201,
        b: 202,
        a: 255,
    };
    const DOT: Rgba = Rgba {
        r: 10,
        g: 120,
        b: 250,
        a: 255,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn alpha_at(pixels: &[u8], size: usize, x: usize, y: usize) -> u8 {
        pixels[(y * size + x) * 4 + 3]
    }

    fn rgb_at(pixels: &[u8], size: usize, x: usize, y: usize) -> [u8; 3] {
        let i = (y * size + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    }

    #[test]
    fn mark_fades_in_from_nothing_to_full() {
        assert!(mark_opacity(ms(0), false).abs() < 1e-9);
        // Faint during its first frames.
        let early = mark_opacity(ms(40), false);
        assert!(early > 0.0 && early < 0.1, "{early}");
        assert!((mark_opacity(ms(320), false) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn mark_breathes_down_to_sixty_percent_and_back_once_in() {
        // Half a breath (900 ms) after the fade in ended: the deepest point.
        assert!((mark_opacity(ms(320 + 900), false) - 0.6).abs() < 1e-9);
        // A whole breath later: full again.
        assert!((mark_opacity(ms(320 + 1800), false) - 1.0).abs() < 1e-9);
        for n in (320..5000).step_by(10) {
            let o = mark_opacity(ms(n), false);
            assert!((0.6 - 1e-9..=1.0 + 1e-9).contains(&o), "{n} ms: {o}");
        }
    }

    #[test]
    fn mark_is_full_and_still_with_reduced_motion() {
        for n in [0, 16, 150, 900, 4000] {
            assert_eq!(mark_opacity(ms(n), true), 1.0);
        }
    }

    #[test]
    fn cover_lifts_over_its_duration() {
        assert_eq!(lift_opacity(ms(0), false), 1.0);
        let mid = lift_opacity(ms(70), false);
        assert!(mid > 0.0 && mid < 0.5, "{mid}");
        assert!(lift_opacity(LIFT, false).abs() < 1e-9);
        assert!(!lifted(ms(139), false));
        assert!(lifted(LIFT, false));
    }

    #[test]
    fn cover_goes_at_once_with_reduced_motion() {
        assert_eq!(lift_opacity(ms(0), true), 0.0);
        assert!(lifted(ms(0), true));
    }

    #[test]
    fn faded_colour_keeps_its_hue_and_scales_its_alpha() {
        let ground = Rgba {
            r: 0x1c,
            g: 0x1c,
            b: 0x1e,
            a: 255,
        };
        assert_eq!(faded_argb(ground, 1.0), 0xFF1C_1C1E);
        assert_eq!(faded_argb(ground, 0.5), 0x801C_1C1E);
        assert_eq!(faded_argb(ground, 0.0), 0x001C_1C1E);
        // Out of range opacities are clamped, never wrapped.
        assert_eq!(faded_argb(ground, 2.0), 0xFF1C_1C1E);
        assert_eq!(faded_argb(ground, -1.0), 0x001C_1C1E);
    }

    #[test]
    fn mark_is_a_ring_around_a_dot_with_clear_space_between() {
        let size = 64;
        let pixels = mark_pixels(size, RING, DOT);
        assert_eq!(pixels.len(), size * size * 4);
        // The centre is the dot, fully covered.
        assert_eq!(alpha_at(&pixels, size, 32, 32), 255);
        assert_eq!(rgb_at(&pixels, size, 32, 32), [10, 120, 250]);
        // Between the dot (radius 8 px) and the ring (from 28 px): clear.
        assert_eq!(alpha_at(&pixels, size, 32 + 16, 32), 0);
        // On the ring, halfway through its stroke (28 to 32 px from the centre).
        assert_eq!(alpha_at(&pixels, size, 32 + 29, 32), 255);
        assert_eq!(rgb_at(&pixels, size, 32 + 29, 32), [200, 201, 202]);
        // The corners lie outside the ring.
        for (x, y) in [(0, 0), (63, 0), (0, 63), (63, 63)] {
            assert_eq!(alpha_at(&pixels, size, x, y), 0, "({x}, {y})");
        }
    }

    #[test]
    fn mark_edges_are_partly_covered() {
        let size = 32;
        let pixels = mark_pixels(size, RING, DOT);
        // The ring's outer edge crosses the pixels near the square's edge diagonally,
        // so some are neither clear nor fully covered.
        let partial = (0..size * size)
            .map(|i| pixels[i * 4 + 3])
            .filter(|&a| a > 0 && a < 255)
            .count();
        assert!(partial > 0);
    }

    #[test]
    fn mark_follows_the_alpha_of_its_colours() {
        let half = Rgba { a: 128, ..RING };
        let pixels = mark_pixels(64, half, DOT);
        assert_eq!(alpha_at(&pixels, 64, 32 + 29, 32), 128);
    }

    #[test]
    fn opacity_scales_every_alpha_and_nothing_else() {
        let pixels = [10, 20, 30, 255, 40, 50, 60, 100, 1, 2, 3, 0];
        assert_eq!(
            with_opacity(&pixels, 0.5),
            vec![10, 20, 30, 128, 40, 50, 60, 50, 1, 2, 3, 0]
        );
        assert_eq!(with_opacity(&pixels, 1.0), pixels.to_vec());
        assert_eq!(
            with_opacity(&pixels, 0.0),
            vec![10, 20, 30, 0, 40, 50, 60, 0, 1, 2, 3, 0]
        );
    }
}
