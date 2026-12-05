//! The dock: a panel of developer tools beside or below the pages, in the browser
//! window.
//!
//! The dock is the browser's own component. It holds a splitter on the edge that faces
//! the pages, a header the UI page draws (its name, the tools, the side toggle and the
//! close button) and the tool under the header; today the only tool is DevTools'
//! frontend for the active tab (see `devtools`).
//!
//! The dock is laid out next to the pages, `[pages][spacer][dock]` along the side's
//! axis, rather than in an overlay: an overlay over the page area would slide over the
//! sidebar when it is on the same side, and Views cannot clip a view that keeps its
//! size inside a smaller panel (`BoxLayout` shrinks it). The dock opens and closes by
//! moving room between the spacer and the dock while their sum stays the same, so the
//! pages are laid out once per opening or closing, never on a frame of the motion.
//! Everything here is in DIP.

use crate::ui::surface::{Area, Margins};
use serde::{Deserialize, Serialize};

/// Which side of the pages the dock is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    #[default]
    Right,
    Bottom,
}

/// Share of the room beside (or below) the pages that the dock's tools take, in
/// permille, by default on each side.
pub const DEFAULT_SHARE_RIGHT: u32 = 400;
pub const DEFAULT_SHARE_BOTTOM: u32 = 350;
/// The smallest and largest share: neither the pages nor the tools may become too
/// small to use, at any window size.
pub const MIN_SHARE: u32 = 150;
pub const MAX_SHARE: u32 = 800;

/// The default share on `side`.
pub fn default_share(side: DockSide) -> u32 {
    match side {
        DockSide::Right => DEFAULT_SHARE_RIGHT,
        DockSide::Bottom => DEFAULT_SHARE_BOTTOM,
    }
}

/// The room along `side`'s axis inside `area` once `margins` are taken off: what the
/// pages, the splitter and the tools share.
fn room(area: Area, margins: Margins, side: DockSide) -> i32 {
    match side {
        DockSide::Right => area.width - margins.left - margins.right,
        DockSide::Bottom => area.height - margins.top - margins.bottom,
    }
}

/// The dock's size at rest along `side`'s axis (the splitter, `gap` wide, and the
/// tools), in the area `area` that holds the pages and the dock, whose pages are inset
/// by `margins` without the dock. The tools take `share` permille of the room left once
/// the splitter is taken off, at least one DIP, and leave the pages one at least.
pub fn rest_size(area: Area, margins: Margins, side: DockSide, share: u32, gap: i32) -> i32 {
    let share = share.clamp(MIN_SHARE, MAX_SHARE);
    let room = (room(area, margins, side) - gap).max(2);
    // `share` is at most 1000, so the product fits in i64 and the result in `room`.
    let tools = (i64::from(room) * i64::from(share) + 500) / 1000;
    (tools as i32).clamp(1, room - 1) + gap
}

/// The share that puts the splitter's middle under the pointer at `pointer` (in the
/// coordinates of `area`; only the coordinate across the splitter counts), within the
/// limits.
pub fn share_at(
    pointer: (i32, i32),
    area: Area,
    margins: Margins,
    side: DockSide,
    gap: i32,
) -> u32 {
    let (far_edge, at) = match side {
        DockSide::Right => (area.right() - margins.right, pointer.0),
        DockSide::Bottom => (area.bottom() - margins.bottom, pointer.1),
    };
    let room = (room(area, margins, side) - gap).max(1);
    let tools = far_edge - at - gap / 2;
    let share = (i64::from(tools) * 1000 + i64::from(room) / 2).div_euclid(i64::from(room));
    // Clamped in i64 first, so the conversion cannot fail.
    u32::try_from(share.clamp(i64::from(MIN_SHARE), i64::from(MAX_SHARE))).unwrap_or(MIN_SHARE)
}

/// How much of the dock, at rest `rest` long, is on screen when `shown` (0 to 1) of it
/// is; the spacer before it takes the rest, so the pages keep their size.
pub fn split(rest: i32, shown: f64) -> (i32, i32) {
    let rest = rest.max(0);
    // At most `rest`, so it fits in i32.
    let dock = (f64::from(rest) * shown.clamp(0.0, 1.0)).round() as i32;
    (rest - dock, dock)
}

/// Length of the dock's motion when it opens and when it closes, in ms: the short
/// durations the interface uses for everything that moves (`ui/src/styles/`).
pub const OPEN_MS: u64 = 220;
pub const CLOSE_MS: u64 = 180;

/// The browser's spring, `--spring: cubic-bezier(0.22, 1.18, 0.36, 1)` in
/// `ui/src/styles/tokens.css`, at `time` (0 to 1) of the motion. Its slight overshoot is cut
/// off: the pages keep their size during the motion, so the dock has no room to
/// overshoot into.
pub fn spring(time: f64) -> f64 {
    cubic_bezier((0.22, 1.18), (0.36, 1.0), time).min(1.0)
}

/// Length of a motion that bounces (`bounce`), in ms: long enough for the overshoot and
/// its return to read as one motion. The UI page waits as long for the sidebar to
/// widen before a sheet rises (`SIDEBAR_MOTION_MS` in `ui/src/sheets/sheet.tsx`).
pub const BOUNCE_MS: u64 = 420;

/// A damped spring at `time` (0 to 1) of the motion: it passes its end by about 7 %
/// around a third of the way, comes back and rests exactly at 1 when `time` is 1. For
/// what has room to overshoot, such as the sidebar, whose width the pages follow.
pub fn bounce(time: f64) -> f64 {
    let time = time.clamp(0.0, 1.0);
    // Damping 5 and one oscillation over the motion; the `1 - time` factor brings the
    // remainder (e^-5, under 1 %) to rest at the end instead of cutting it off.
    1.0 - (1.0 - time) * (-5.0 * time).exp() * (std::f64::consts::TAU * time).cos()
}

/// The CSS easing `cubic-bezier(p1, p2)` at `time` (0 to 1): the curve's y where its x
/// is `time`, found by bisection (x grows with t for control points with x in 0..=1).
fn cubic_bezier(p1: (f64, f64), p2: (f64, f64), time: f64) -> f64 {
    let time = time.clamp(0.0, 1.0);
    let at = |a: f64, b: f64, t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (low + high) / 2.0;
        if at(p1.0, p2.0, mid) < time {
            low = mid;
        } else {
            high = mid;
        }
    }
    at(p1.1, p2.1, (low + high) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: i32 = 8;

    /// The pages' area, 1000x600 at (200, 50), with the margins of a sidebar on the
    /// left and no top bar: 8 DIP at the top, right and bottom.
    fn area() -> Area {
        Area {
            x: 200,
            y: 50,
            width: 1000,
            height: 600,
        }
    }

    fn margins() -> Margins {
        Margins {
            left: 0,
            top: 8,
            right: 8,
            bottom: 8,
        }
    }

    #[test]
    fn a_right_dock_takes_its_share_of_the_width_beside_the_pages() {
        // Room 1000 - 8 = 992; without the splitter 984; 40 % of it is 393.6 -> 394,
        // plus the splitter.
        assert_eq!(
            rest_size(area(), margins(), DockSide::Right, 400, GAP),
            394 + 8
        );
    }

    #[test]
    fn a_bottom_dock_takes_its_share_of_the_height_below_the_pages() {
        // Room 600 - 16 = 584; without the splitter 576; 35 % of it is 201.6 -> 202.
        assert_eq!(
            rest_size(area(), margins(), DockSide::Bottom, 350, GAP),
            202 + 8
        );
    }

    #[test]
    fn shares_outside_the_limits_are_held_to_them() {
        let size = |share| rest_size(area(), margins(), DockSide::Right, share, GAP);
        assert_eq!(size(0), size(MIN_SHARE));
        assert_eq!(size(5000), size(MAX_SHARE));
        assert_eq!(size(u32::MAX), size(MAX_SHARE));
        // 15 % of 984 is 147.6 -> 148; 80 % is 787.2 -> 787.
        assert_eq!(size(MIN_SHARE), 148 + 8);
        assert_eq!(size(MAX_SHARE), 787 + 8);
    }

    #[test]
    fn a_tiny_window_still_leaves_room_for_the_tools() {
        for width in [0, 1, 2, 9, 10, 11, 20] {
            let tiny = Area { width, ..area() };
            let size = rest_size(tiny, margins(), DockSide::Right, MAX_SHARE, GAP);
            assert!(size > GAP, "width {width}: {size}");
        }
    }

    #[test]
    fn the_splitter_under_the_pointer_gives_back_the_share() {
        for side in [DockSide::Right, DockSide::Bottom] {
            for share in [MIN_SHARE, 333, 400, 650, MAX_SHARE] {
                let size = rest_size(area(), margins(), side, share, GAP);
                // The splitter's middle, `size` from the far edge inside the margins.
                let middle = match side {
                    DockSide::Right => (area().right() - margins().right - size + GAP / 2, 0),
                    DockSide::Bottom => (0, area().bottom() - margins().bottom - size + GAP / 2),
                };
                let back = share_at(middle, area(), margins(), side, GAP);
                // Rounding to whole DIP moves it by at most a permille or two.
                assert!(back.abs_diff(share) <= 2, "{side:?} {share} -> {back}");
            }
        }
    }

    #[test]
    fn dragging_past_either_end_stops_at_the_limits() {
        let right = |x| share_at((x, 0), area(), margins(), DockSide::Right, GAP);
        assert_eq!(right(-100_000), MAX_SHARE);
        assert_eq!(right(100_000), MIN_SHARE);
        let bottom = |y| share_at((0, y), area(), margins(), DockSide::Bottom, GAP);
        assert_eq!(bottom(-100_000), MAX_SHARE);
        assert_eq!(bottom(100_000), MIN_SHARE);
        // Only the coordinate across the splitter counts.
        assert_eq!(
            right(700),
            share_at((700, 99_999), area(), margins(), DockSide::Right, GAP)
        );
        // 1192 - 700 - 4 = 488 of 984 -> 495.9 -> 496 permille.
        assert_eq!(right(700), 496);
    }

    #[test]
    fn the_spacer_and_the_dock_always_add_up_to_the_dock_at_rest() {
        assert_eq!(split(400, 0.0), (400, 0));
        assert_eq!(split(400, 1.0), (0, 400));
        assert_eq!(split(400, 0.25), (300, 100));
        // 0.333 * 401 = 133.5 -> 134.
        assert_eq!(split(401, 0.333), (267, 134));
        for step in 0..=20 {
            let (spacer, dock) = split(437, f64::from(step) / 20.0);
            assert_eq!(spacer + dock, 437);
        }
        // Never beyond the dock at rest, whatever the motion asks for.
        assert_eq!(split(400, 1.3), (0, 400));
        assert_eq!(split(400, -0.2), (400, 0));
        assert_eq!(split(-5, 0.5), (0, 0));
    }

    #[test]
    fn the_bounce_starts_and_ends_at_rest_and_overshoots_once_by_a_few_percent() {
        assert!(bounce(0.0).abs() < 1e-9);
        assert!((bounce(1.0) - 1.0).abs() < 1e-9);
        let ys: Vec<f64> = (0..=400).map(|i| bounce(f64::from(i) / 400.0)).collect();
        let (peak_at, peak) = ys
            .iter()
            .copied()
            .enumerate()
            .fold(
                (0, f64::MIN),
                |best, (i, y)| if y > best.1 { (i, y) } else { best },
            );
        // Past the end by a few percent, a third of the way in.
        assert!(peak > 1.04 && peak < 1.09, "peak {peak}");
        assert!((100..200).contains(&peak_at), "peak at {peak_at}");
        // Rising until the peak, then never back under 99 %: one bounce, no wobble.
        assert!(ys[..peak_at].windows(2).all(|w| w[1] >= w[0]));
        assert!(ys[peak_at..].iter().all(|&y| y > 0.99));
    }

    #[test]
    fn the_bounce_stays_put_outside_its_motion() {
        assert_eq!(bounce(-1.0), bounce(0.0));
        assert_eq!(bounce(2.0), bounce(1.0));
    }

    #[test]
    fn the_spring_starts_and_ends_at_rest_and_never_overshoots() {
        assert!(spring(0.0).abs() < 1e-9);
        assert!((spring(1.0) - 1.0).abs() < 1e-9);
        for step in 0..=100 {
            let y = spring(f64::from(step) / 100.0);
            assert!((0.0..=1.0).contains(&y), "{step}: {y}");
        }
        // The curve itself overshoots: its first y control point is above 1.
        let peak = (0..=100)
            .map(|s| cubic_bezier((0.22, 1.18), (0.36, 1.0), f64::from(s) / 100.0))
            .fold(0.0, f64::max);
        assert!(peak > 1.0, "{peak}");
    }

    #[test]
    fn the_spring_is_fast_early_like_its_css_curve() {
        // cubic-bezier(0.22, 1.18, 0.36, 1) at its own parameter t = 0.3:
        // x = 3(0.49)(0.3)(0.22) + 3(0.7)(0.09)(0.36) + 0.027 = 0.19206,
        // y = 3(0.49)(0.3)(1.18) + 3(0.7)(0.09)(1.0) + 0.027 = 0.73638.
        let y = cubic_bezier((0.22, 1.18), (0.36, 1.0), 0.192_06);
        assert!((y - 0.736_38).abs() < 1e-3, "{y}");
        assert!(spring(0.5) > 0.9);
    }
}
