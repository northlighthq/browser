//! The startup cover: what the window shows from the moment it appears until the UI page
//! has drawn its first frame.
//!
//! The window appears before the UI page has drawn anything: the sidebar is empty, the
//! first tab paints its default white before its page loads, and the page moves down
//! when the top bar arrives. A cover in the window's ground colour hides all of that,
//! so a fast start shows only the ground and then the finished interface fading in.
//! The cover is one native overlay (the UI page cannot draw before it has loaded), so
//! this module only decides how much of it shows at each moment; `shell::startup_cover`
//! puts it on the window.
//!
//! The cover never waits for anything: it starts lifting as soon as the UI page reports
//! its first frame. Motion is opacity only, and with reduced motion the cover goes at
//! once.

use std::time::Duration;

use theme::{Curve, Rgba};

/// How long the cover takes to fade away once the UI page has drawn: the interface
/// fades in from the ground.
pub const LIFT: Duration = Duration::from_millis(140);

/// The opacity curve of the cover's lift: the UI page's `--ease`
/// (`ui/src/styles/tokens.css`), which the interface's own fades use.
const EASE: Curve = Curve([0.2, 0.8, 0.2, 1.0]);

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

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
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
}
