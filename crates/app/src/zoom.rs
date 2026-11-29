//! Page zoom steps.
//!
//! CEF takes a zoom *level*: the page scale is `1.2 ^ level`. People think in
//! percentages, so the browser steps through the same percentages as Chromium's zoom
//! menu and converts at the edge.

/// Zoom percentages offered by Ctrl+Plus and Ctrl+Minus, as in Chromium
/// (`zoom::kPresetZoomFactors`).
pub const STEPS: &[f64] = &[
    25.0, 33.0, 50.0, 67.0, 75.0, 80.0, 90.0, 100.0, 110.0, 125.0, 150.0, 175.0, 200.0, 250.0,
    300.0, 400.0, 500.0,
];

/// Page scale in percent for a CEF zoom level.
pub fn percent(level: f64) -> f64 {
    100.0 * 1.2f64.powf(level)
}

/// CEF zoom level for a page scale in percent (`percent` must be positive).
pub fn level(percent: f64) -> f64 {
    (percent / 100.0).ln() / 1.2f64.ln()
}

/// The next step above (`zoom_in`) or below the current level, or `None` at the end of
/// the range. A level between steps moves to the nearest step in that direction.
pub fn step(current_level: f64, zoom_in: bool) -> Option<f64> {
    // Tolerance for levels that came back from CEF as a step's level plus rounding.
    const EPSILON: f64 = 0.5;
    let current = percent(current_level);
    let next = if zoom_in {
        STEPS.iter().copied().find(|&p| p > current + EPSILON)
    } else {
        STEPS.iter().rev().copied().find(|&p| p < current - EPSILON)
    };
    next.map(level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn level_zero_is_one_hundred_percent() {
        assert!(close(percent(0.0), 100.0));
        assert!(close(level(100.0), 0.0));
    }

    #[test]
    fn one_level_is_a_factor_of_one_point_two() {
        assert!(close(percent(1.0), 120.0));
        assert!(close(percent(-1.0), 100.0 / 1.2));
    }

    #[test]
    fn levels_and_percent_round_trip_for_every_step() {
        for &p in STEPS {
            assert!(close(percent(level(p)), p), "{p}");
        }
    }

    #[test]
    fn steps_follow_the_preset_list() {
        let at = |p: f64| level(p);
        assert!(close(percent(step(at(100.0), true).unwrap()), 110.0));
        assert!(close(percent(step(at(100.0), false).unwrap()), 90.0));
        assert!(close(percent(step(at(110.0), true).unwrap()), 125.0));
    }

    #[test]
    fn levels_between_steps_move_to_the_nearest_step() {
        // 115 % lies between 110 % and 125 %.
        assert!(close(percent(step(level(115.0), true).unwrap()), 125.0));
        assert!(close(percent(step(level(115.0), false).unwrap()), 110.0));
    }

    #[test]
    fn the_range_ends_at_the_first_and_last_steps() {
        assert_eq!(step(level(500.0), true), None);
        assert_eq!(step(level(25.0), false), None);
    }
}
