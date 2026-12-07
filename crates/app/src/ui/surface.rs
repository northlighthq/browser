//! Placement of menus and dropdowns on the surface over the window.
//!
//! The UI page draws menus on a popup of its own that the browser keeps in an overlay
//! over the window (see `adopt_surface` in `shell/overlay/`). A browser view cannot be
//! transparent, so the overlay covers only the menu's panels and their shadow, and what
//! it hides is painted under them from snapshots of the views below. Everything here is
//! in window coordinates (DIP); the UI page measures the panels and the browser places
//! them, so that the overlay is sized once per menu and never moves while it is open.

/// A rectangle in window coordinates, in DIP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// The part of `self` inside `other`, if any.
    pub fn intersect(&self, other: &Area) -> Option<Area> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > x && bottom > y).then_some(Area {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }

    /// The smallest area holding both.
    pub fn union(&self, other: &Area) -> Area {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Area {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// Margin kept between a menu (or card) and the window's edges, in DIP.
pub const EDGE: i32 = 6;

/// Extra room on each side of an area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Margins {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Where a panel goes, and the corner it grows from (its animation's origin).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub area: Area,
    pub from_right: bool,
    pub from_bottom: bool,
}

/// The part of a window's client area `client` (in screen DIP) that the screen shows,
/// as a size from the client area's origin: the client area cut at the right and bottom
/// edges of the display's work area `work`. A frameless window maximized on Windows
/// reaches past the screen by its invisible borders, and menus placed against the full
/// client area were cut off at the bottom.
pub fn visible_size(client: Area, work: Area) -> (i32, i32) {
    let width = client.right().min(work.right()) - client.x;
    let height = (client.y + client.height).min(work.y + work.height) - client.y;
    (width.clamp(0, client.width), height.clamp(0, client.height))
}

/// Places a menu of `width` x `height` opened at `(x, y)` inside a window of `window`
/// size: to the right of and below the point, moved left to fit, and opened upwards
/// when there is room above, else as low as fits.
pub fn place_root((x, y): (i32, i32), (width, height): (i32, i32), window: (i32, i32)) -> Placed {
    let (window_width, window_height) = window;
    let mut placed = Placed {
        area: Area {
            x,
            y,
            width,
            height,
        },
        from_right: false,
        from_bottom: false,
    };
    if x + width > window_width - EDGE {
        placed.area.x = EDGE.max(window_width - EDGE - width);
        placed.from_right = true;
    }
    if y + height > window_height - EDGE {
        placed.area.y = if y - height >= EDGE {
            y - height
        } else {
            EDGE.max(window_height - EDGE - height)
        };
        placed.from_bottom = true;
    }
    placed
}

/// Gap between a menu and a submenu beside it, in DIP: each panel keeps its whole edge,
/// rather than one lying over the other's.
const SUB_GAP: i32 = 4;

/// Places a submenu of `width` x `height` next to its row, which spans `row_top` to
/// `row_bottom` in `parent`: on the right of the parent, else on the left, else (the
/// window is narrower than both menus side by side) over the parent below its row, or
/// above it near the bottom, so the row stays visible.
pub fn place_sub(
    parent: Area,
    (row_top, row_bottom): (i32, i32),
    (width, height): (i32, i32),
    window: (i32, i32),
) -> Placed {
    let (window_width, window_height) = window;
    // Submenus stand `SUB_GAP` beside their parent and line up with the row's text.
    let mut x = parent.right() + SUB_GAP;
    let mut y = EDGE.max((row_top - 4).min(window_height - EDGE - height));
    let mut from_right = false;
    let mut from_bottom = false;
    if x + width > window_width - EDGE && parent.x - width - SUB_GAP >= EDGE {
        x = parent.x - width - SUB_GAP;
        from_right = true;
    } else if x + width > window_width - EDGE {
        x = EDGE.max((parent.x + 20).min(window_width - EDGE - width));
        if row_bottom + height <= window_height - EDGE {
            y = row_bottom;
        } else {
            y = EDGE.max(row_top - height);
            from_bottom = true;
        }
    }
    Placed {
        area: Area {
            x,
            y,
            width,
            height,
        },
        from_right,
        from_bottom,
    }
}

/// Gap between the address field and a card it opens, in DIP.
pub const CARD_GAP: i32 = 6;
/// The least height a card is given, even in a very short window, in DIP.
const CARD_MIN_HEIGHT: i32 = 120;

/// How far a card's edge stays from the centre of the icon that opened it, at least, in
/// DIP: the icon is always over the card, clear of its rounded corner.
pub const CARD_ICON_MARGIN: i32 = 12;

/// Places a card of `width` x `height` opened by the icon at `icon`, below the address
/// field at `field`. The card always spans the icon's centre (with
/// [`CARD_ICON_MARGIN`]), so it visibly belongs to that icon; within that, it lines up
/// with the field's edge on the icon's side when it can, else hangs from the icon
/// towards the field's other end, else from the icon the other way, else is centred on
/// the icon within the window. It moves up only when the window is shorter than the
/// card. `from_right` tells the side it grows from.
///
/// `icon` has its edges rounded to whole DIP, so the icon's real centre may lie up to
/// half a DIP either side of `icon`'s: the margin is kept from all of those centres.
pub fn place_card(
    field: Area,
    icon: Area,
    (width, height): (i32, i32),
    window: (i32, i32),
) -> Placed {
    let (window_width, window_height) = window;
    let center = icon.x + icon.width / 2;
    // The real centre is within half a DIP of `icon`'s, which is `twice / 2`: these are
    // the whole DIP at or beyond either end of that range.
    let twice = 2 * icon.x + icon.width;
    let (lowest, highest) = ((twice - 1).div_euclid(2), (twice + 2).div_euclid(2));
    let fits = |x: i32| {
        x >= EDGE
            && x + width <= window_width - EDGE
            && lowest >= x + CARD_ICON_MARGIN
            && highest <= x + width - CARD_ICON_MARGIN
    };
    let on_right = center > field.x + field.width / 2;
    let candidates = if on_right {
        [
            (field.right() - width, true),
            (highest + CARD_ICON_MARGIN - width, true),
            (lowest - CARD_ICON_MARGIN, false),
        ]
    } else {
        [
            (field.x, false),
            (lowest - CARD_ICON_MARGIN, false),
            (highest + CARD_ICON_MARGIN - width, true),
        ]
    };
    let (x, from_right) = candidates
        .into_iter()
        .find(|&(x, _)| fits(x))
        .unwrap_or_else(|| {
            let centred = center - width / 2;
            (EDGE.max(centred.min(window_width - EDGE - width)), on_right)
        });
    let mut y = field.bottom() + CARD_GAP;
    if y + height > window_height - EDGE {
        y = EDGE.max(window_height - EDGE - height);
    }
    Placed {
        area: Area {
            x,
            y,
            width,
            height,
        },
        from_right,
        from_bottom: false,
    }
}

/// Gap between a login field and the dropdown or card that hangs from it, in DIP.
pub const FIELD_GAP: i32 = 4;

/// Places a panel of `width` x `height` that hangs from `anchor` (a page's login field,
/// the address field, a row of the settings), `gap` DIP away from it: below it when it
/// fits there, else above it when it fits there (growing upwards, `from_bottom`), else
/// on the side with more room, kept inside the window. With `end` it lines up with the
/// anchor's right edge (and grows from it, `from_right`), else with its left edge; either
/// way it moves sideways only as far as the window's edges require.
pub fn place_from(
    anchor: Area,
    (width, height): (i32, i32),
    window: (i32, i32),
    gap: i32,
    end: bool,
) -> Placed {
    let (window_width, window_height) = window;
    let wanted = if end {
        anchor.right() - width
    } else {
        anchor.x
    };
    let x = EDGE.max(wanted.min(window_width - EDGE - width));
    let below = anchor.bottom() + gap;
    let room_below = window_height - EDGE - below;
    let room_above = anchor.y - gap - EDGE;
    let (y, from_bottom) = if height <= room_below {
        (below, false)
    } else if height <= room_above {
        (anchor.y - gap - height, true)
    } else if room_above > room_below {
        (EDGE, true)
    } else {
        (EDGE.max(below.min(window_height - EDGE - height)), false)
    };
    Placed {
        area: Area {
            x,
            y,
            width,
            height,
        },
        from_right: end,
        from_bottom,
    }
}

/// The tallest a card opened below the address field at `field` may be: down to the
/// window's bottom margin, but never less than a usable minimum.
pub fn card_max_height(field: Area, window: (i32, i32)) -> i32 {
    (window.1 - EDGE - field.bottom() - CARD_GAP).max(CARD_MIN_HEIGHT)
}

/// Room a plugin modal leaves to each edge of the window, in DIP.
pub const MODAL_MARGIN: i32 = 48;

/// The largest a plugin modal of each size is, in DIP: width, and the height its
/// content may grow to before it scrolls (components, section 6.1).
pub fn modal_bounds(size: ipc::request::ModalSize) -> (i32, i32) {
    use ipc::request::ModalSize;
    match size {
        ModalSize::Small => (320, 240),
        ModalSize::Medium => (480, 480),
        ModalSize::Large => (720, 640),
    }
}

/// The width a plugin modal of `size` is drawn at in a window of `window`: its size's
/// width, less what the window lacks for [`MODAL_MARGIN`] on both sides.
pub fn modal_width(size: ipc::request::ModalSize, window: (i32, i32)) -> i32 {
    modal_bounds(size).0.min(window.0 - 2 * MODAL_MARGIN).max(0)
}

/// A plugin modal's place: centred over the window, at [`modal_width`] and the height
/// its content was measured at, at most its size's height and the window's less the
/// margins (the content then scrolls).
pub fn place_modal(size: ipc::request::ModalSize, measured: i32, window: (i32, i32)) -> Area {
    let width = modal_width(size, window);
    let height = measured
        .min(modal_bounds(size).1)
        .min(window.1 - 2 * MODAL_MARGIN)
        .max(0);
    Area {
        x: (window.0 - width) / 2,
        y: (window.1 - height) / 2,
        width,
        height,
    }
}

/// The overlay that shows `panels`: their union, within the window. `None` without
/// panels. Panels cast no shadow past their edges: a browser view is opaque, so every
/// pixel of the overlay outside the panels had to be painted from snapshots of the views
/// under it, and the menu waited 150-300 ms for them before it could be shown.
pub fn cover(panels: &[Area], window: (i32, i32)) -> Option<Area> {
    let union = panels.iter().copied().reduce(|a, b| a.union(&b))?;
    union.intersect(&Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    })
}

/// Size of a JPEG from its frame header (the first SOF segment), or `None` if it is not
/// a JPEG or the header is missing or cut short. Snapshots and the veil are JPEGs: a
/// page with a photo took 147 ms to encode as PNG (1.6 MB) and 62 ms as JPEG (200 KB).
pub fn jpeg_size(jpeg: &[u8]) -> Option<(u32, u32)> {
    if jpeg.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut at = 2;
    loop {
        if *jpeg.get(at)? != 0xFF {
            return None;
        }
        let marker = *jpeg.get(at + 1)?;
        match marker {
            // Fill bytes before a marker.
            0xFF => at += 1,
            // Markers without a segment: TEM and the restart markers.
            0x01 | 0xD0..=0xD7 => at += 2,
            // Start of scan or end of image before any frame header.
            0xDA | 0xD9 => return None,
            _ => {
                let len = usize::from(u16::from_be_bytes([*jpeg.get(at + 2)?, *jpeg.get(at + 3)?]));
                if len < 2 {
                    return None;
                }
                // SOF0-SOF15, except DHT (C4), JPG (C8) and DAC (CC), which share the range.
                if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    let segment = jpeg.get(at + 4..at + 2 + len)?;
                    let height = u16::from_be_bytes([*segment.get(1)?, *segment.get(2)?]);
                    let width = u16::from_be_bytes([*segment.get(3)?, *segment.get(4)?]);
                    return Some((u32::from(width), u32::from(height)));
                }
                at += 2 + len;
            }
        }
    }
}

/// Whether a snapshot of `size` pixels shows a view of `area` at `scale` pixels per DIP;
/// rounding allows one pixel either way. Anything else is not drawn under a menu.
pub fn snapshot_fits(size: (u32, u32), area: &Area, scale: f32) -> bool {
    let expect = |dip: i32| (f64::from(dip) * f64::from(scale)).round();
    let close = |got: u32, dip: i32| (f64::from(got) - expect(dip)).abs() <= 1.0;
    close(size.0, area.width) && close(size.1, area.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maximized_window_is_cut_at_the_work_area() {
        // Maximized without a frame: 8 DIP past every edge of a 1920x1040 work area.
        let client = area(-8, -8, 1936, 1056);
        assert_eq!(visible_size(client, area(0, 0, 1920, 1040)), (1928, 1048));
    }

    #[test]
    fn a_window_inside_the_work_area_keeps_its_size() {
        let client = area(100, 80, 1280, 800);
        assert_eq!(visible_size(client, area(0, 0, 1920, 1040)), (1280, 800));
    }

    #[test]
    fn a_window_past_the_screen_edge_keeps_only_what_shows() {
        let client = area(1800, 900, 1280, 800);
        assert_eq!(visible_size(client, area(0, 0, 1920, 1040)), (120, 140));
        // Entirely off the work area: nothing shows.
        assert_eq!(
            visible_size(area(3000, 2000, 100, 100), area(0, 0, 1920, 1040)),
            (0, 0)
        );
    }

    const WINDOW: (i32, i32) = (1000, 700);

    #[test]
    fn a_panel_hangs_below_its_anchor_when_it_fits() {
        let field = area(200, 100, 180, 24);
        let placed = place_from(field, (240, 120), WINDOW, FIELD_GAP, false);
        // Left edges line up, 4 DIP below the field's bottom (124).
        assert_eq!(placed.area, area(200, 128, 240, 120));
        assert!(!placed.from_right && !placed.from_bottom);
    }

    #[test]
    fn a_panel_without_room_below_goes_above_its_anchor_and_grows_upwards() {
        // The field ends at 660: 700 - 6 - 664 leaves 30 DIP below it.
        let field = area(200, 636, 180, 24);
        let placed = place_from(field, (240, 120), WINDOW, FIELD_GAP, false);
        // 636 - 4 - 120
        assert_eq!(placed.area, area(200, 512, 240, 120));
        assert!(placed.from_bottom);
    }

    #[test]
    fn a_panel_too_tall_for_either_side_takes_the_roomier_one() {
        // 290 DIP above the anchor, 360 below: neither holds 500, so below, moved up.
        let below = place_from(area(10, 300, 100, 30), (200, 500), WINDOW, 4, false);
        // 700 - 6 - 500
        assert_eq!(below.area, area(10, 194, 200, 500));
        assert!(!below.from_bottom);
        // 500 above, 150 below: above, from the window's top margin.
        let above = place_from(area(10, 510, 100, 30), (200, 520), WINDOW, 4, false);
        assert_eq!(above.area.y, EDGE);
        assert!(above.from_bottom);
    }

    #[test]
    fn a_panel_lined_up_with_the_anchors_right_edge_grows_from_it() {
        let row = area(500, 200, 400, 40);
        let placed = place_from(row, (336, 200), WINDOW, 6, true);
        // 900 - 336, 240 + 6
        assert_eq!(placed.area, area(564, 246, 336, 200));
        assert!(placed.from_right);
    }

    #[test]
    fn a_panel_moves_sideways_only_as_far_as_the_window_edges_require() {
        // Lined up with a field near the right edge: 1000 - 6 - 300.
        let near_right = place_from(area(900, 100, 80, 24), (300, 100), WINDOW, 4, false);
        assert_eq!(near_right.area.x, 694);
        // Lined up with the right edge of an anchor near the left edge.
        let near_left = place_from(area(0, 100, 100, 24), (300, 100), WINDOW, 4, true);
        assert_eq!(near_left.area.x, EDGE);
    }

    fn area(x: i32, y: i32, width: i32, height: i32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_menu_opens_below_and_right_of_the_point_when_it_fits() {
        let placed = place_root((100, 200), (200, 300), WINDOW);
        assert_eq!(placed.area, area(100, 200, 200, 300));
        assert!(!placed.from_right && !placed.from_bottom);
    }

    #[test]
    fn a_menu_near_the_right_edge_moves_left_to_keep_the_edge_margin() {
        let placed = place_root((900, 100), (200, 100), WINDOW);
        // 1000 - 6 - 200
        assert_eq!(placed.area.x, 794);
        assert!(placed.from_right);
    }

    #[test]
    fn a_menu_near_the_bottom_opens_upwards_when_there_is_room_above() {
        let placed = place_root((100, 650), (200, 300), WINDOW);
        assert_eq!(placed.area.y, 350);
        assert!(placed.from_bottom);
    }

    #[test]
    fn a_menu_taller_than_the_room_above_and_below_sits_as_low_as_fits() {
        let placed = place_root((100, 250), (200, 500), WINDOW);
        // 250 - 500 < 6: as low as fits, 700 - 6 - 500.
        assert_eq!(placed.area.y, 194);
        assert!(placed.from_bottom);
    }

    #[test]
    fn a_menu_wider_than_the_window_starts_at_the_edge_margin() {
        let placed = place_root((300, 100), (1200, 100), WINDOW);
        assert_eq!(placed.area.x, EDGE);
    }

    #[test]
    fn a_submenu_opens_on_the_right_of_its_parent_level_with_its_row() {
        let parent = area(100, 100, 200, 300);
        let placed = place_sub(parent, (160, 190), (180, 120), WINDOW);
        // 4 right of the parent (100 + 200 + 4), starts 4 above the row.
        assert_eq!(placed.area, area(304, 156, 180, 120));
        assert!(!placed.from_right);
    }

    #[test]
    fn a_submenu_without_room_on_the_right_opens_on_the_left() {
        let parent = area(700, 100, 200, 300);
        let placed = place_sub(parent, (160, 190), (180, 120), WINDOW);
        // 4 left of the parent: 700 - 180 - 4
        assert_eq!(placed.area.x, 516);
        assert!(placed.from_right);
    }

    #[test]
    fn a_submenu_with_room_on_neither_side_cascades_over_its_parent_below_the_row() {
        let narrow = (400, 700);
        let parent = area(100, 100, 200, 300);
        let placed = place_sub(parent, (160, 190), (180, 120), narrow);
        // min(100 + 20, 400 - 6 - 180) = 120; below the row.
        assert_eq!(placed.area, area(120, 190, 180, 120));
        assert!(!placed.from_bottom);
    }

    #[test]
    fn a_cascaded_submenu_near_the_bottom_goes_above_its_row() {
        let narrow = (400, 700);
        let parent = area(100, 300, 200, 390);
        let placed = place_sub(parent, (600, 630), (180, 120), narrow);
        assert_eq!(placed.area.y, 480);
        assert!(placed.from_bottom);
    }

    #[test]
    fn a_submenu_near_the_bottom_is_lifted_to_fit() {
        let parent = area(100, 300, 200, 390);
        let placed = place_sub(parent, (650, 680), (180, 120), WINDOW);
        // min(650 - 4, 700 - 6 - 120) = 574
        assert_eq!(placed.area.y, 574);
    }

    /// The sidebar's address field and its icons at the window's scale of the tests.
    const SIDEBAR_FIELD: Area = Area {
        x: 8,
        y: 140,
        width: 232,
        height: 34,
    };

    fn spans(placed: &Placed, icon: Area) -> bool {
        let center = icon.x + icon.width / 2;
        center >= placed.area.x + CARD_ICON_MARGIN
            && center <= placed.area.right() - CARD_ICON_MARGIN
    }

    #[test]
    fn the_lock_card_lines_up_with_the_left_edge_of_the_field() {
        let lock = area(13, 146, 22, 22);
        let placed = place_card(SIDEBAR_FIELD, lock, (344, 400), WINDOW);
        // 140 + 34 + 6
        assert_eq!(placed.area, area(8, 180, 344, 400));
        assert!(!placed.from_right && spans(&placed, lock));
    }

    #[test]
    fn the_shield_card_hangs_from_the_shield_where_the_field_is_too_narrow() {
        // The sidebar's field is narrower than the card: lined up with the field's right
        // edge it would leave the window, so it hangs from the shield to the right
        // instead of taking the lock card's place.
        let shield = area(200, 149, 30, 18);
        let placed = place_card(SIDEBAR_FIELD, shield, (344, 400), WINDOW);
        // The centre is 215 within half a DIP: 214 - 12.
        assert_eq!(placed.area.x, 202);
        assert!(!placed.from_right && spans(&placed, shield));
        let lock = place_card(SIDEBAR_FIELD, area(13, 146, 22, 22), (344, 400), WINDOW);
        assert_ne!(placed.area.x, lock.area.x);
    }

    #[test]
    fn the_shield_card_lines_up_with_the_right_edge_of_a_wide_field() {
        let field = area(300, 10, 500, 34);
        let shield = area(760, 16, 30, 22);
        let placed = place_card(field, shield, (344, 400), WINDOW);
        // 800 - 344
        assert_eq!(placed.area.x, 456);
        assert!(placed.from_right && spans(&placed, shield));
    }

    #[test]
    fn a_card_near_the_window_edge_still_spans_its_icon() {
        // The field reaches the window's right edge; the shield is near it.
        let field = area(700, 10, 294, 34);
        let shield = area(960, 16, 28, 22);
        let placed = place_card(field, shield, (344, 400), WINDOW);
        assert!(placed.area.right() <= WINDOW.0 - EDGE);
        assert!(spans(&placed, shield));
    }

    #[test]
    fn a_card_wider_than_the_window_is_centred_on_its_icon_within_the_window() {
        let placed = place_card(
            area(10, 10, 280, 34),
            area(150, 16, 22, 22),
            (344, 400),
            (300, 700),
        );
        assert_eq!(placed.area.x, EDGE);
    }

    #[test]
    fn every_icon_position_gives_a_card_that_spans_it() {
        // Icons all along a top-bar field: the card always belongs to its icon.
        let field = area(250, 8, 740, 34);
        for x in (field.x..field.right() - 22).step_by(7) {
            let icon = area(x, 14, 22, 22);
            let placed = place_card(field, icon, (344, 400), WINDOW);
            assert!(spans(&placed, icon), "icon at {x}: {:?}", placed.area);
            assert!(placed.area.x >= EDGE && placed.area.right() <= WINDOW.0 - EDGE);
        }
    }

    #[test]
    fn a_card_keeps_its_margin_from_every_centre_a_rounded_icon_may_have() {
        // Icons of odd and even widths all along a field, so that cards hang from them
        // on either side: the icon's real centre may be half a DIP either side of the
        // rounded one, and neither comes nearer to the card's edges than the margin.
        let field = area(250, 8, 740, 34);
        let margin = f64::from(CARD_ICON_MARGIN);
        for width in [21, 22, 33, 34] {
            for x in field.x..field.right() - width {
                let icon = area(x, 14, width, 22);
                let placed = place_card(field, icon, (344, 400), WINDOW);
                let (left, right) = (f64::from(placed.area.x), f64::from(placed.area.right()));
                let middle = f64::from(2 * x + width) / 2.0;
                for center in [middle - 0.5, middle + 0.5] {
                    assert!(
                        center - left >= margin && right - center >= margin,
                        "icon at {x}, {width} wide, centre {center}: {:?}",
                        placed.area
                    );
                }
            }
        }
    }

    #[test]
    fn a_card_taller_than_the_room_below_moves_up_only_as_far_as_needed() {
        let lock = area(13, 401, 22, 22);
        let placed = place_card(area(8, 400, 232, 24), lock, (344, 400), WINDOW);
        // 700 - 6 - 400
        assert_eq!(placed.area.y, 294);
        let huge = place_card(area(8, 400, 232, 24), lock, (344, 5000), WINDOW);
        assert_eq!(huge.area.y, EDGE);
    }

    #[test]
    fn a_card_is_as_tall_as_the_room_below_the_field_with_a_minimum() {
        // 700 - 6 - 44 - 6
        assert_eq!(card_max_height(area(8, 20, 232, 24), WINDOW), 644);
        assert_eq!(card_max_height(area(8, 680, 232, 24), WINDOW), 120);
    }

    #[test]
    fn the_cover_holds_every_panel_and_nothing_more() {
        let panels = [area(100, 100, 200, 300), area(296, 156, 180, 120)];
        let cover = cover(&panels, WINDOW).unwrap();
        // x 100..476, y 100..400
        assert_eq!(cover, area(100, 100, 376, 300));
    }

    #[test]
    fn the_cover_stops_at_the_window_edges() {
        let panels = [area(-10, 600, 200, 150)];
        let cover = cover(&panels, WINDOW).unwrap();
        // x 0..190, y 600..700
        assert_eq!(cover, area(0, 600, 190, 100));
    }

    #[test]
    fn no_panels_need_no_cover() {
        assert_eq!(cover(&[], WINDOW), None);
    }

    /// A JPEG's head up to the end of its frame header: SOI, an APP0 (JFIF) segment, a
    /// segment of `filler` zero bytes, then SOF0 for `width` x `height` with three
    /// components, written by hand from the JPEG specification (ITU-T T.81, B.2.2).
    fn jpeg_head(width: u16, height: u16, filler: usize) -> Vec<u8> {
        let mut head = vec![0xFF, 0xD8];
        head.extend([0xFF, 0xE0, 0x00, 0x10]);
        head.extend(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00");
        head.extend([0xFF, 0xDB]);
        head.extend(u16::try_from(filler + 2).unwrap().to_be_bytes());
        head.extend(vec![0; filler]);
        head.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
        head.extend(height.to_be_bytes());
        head.extend(width.to_be_bytes());
        head.extend([0x03, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        head
    }

    #[test]
    fn jpeg_size_reads_the_frame_header() {
        assert_eq!(jpeg_size(&jpeg_head(1215, 975, 67)), Some((1215, 975)));
        // A progressive frame (SOF2), with a fill byte before its marker.
        let mut progressive = jpeg_head(640, 480, 0);
        let sof = progressive.len() - 19;
        assert_eq!(progressive[sof..sof + 2], [0xFF, 0xC0]);
        progressive[sof + 1] = 0xC2;
        progressive.insert(sof, 0xFF);
        assert_eq!(jpeg_size(&progressive), Some((640, 480)));
    }

    #[test]
    fn jpeg_size_skips_segments_that_share_the_frame_range() {
        // A Huffman table (C4) whose bytes would read as a 32767 x 32767 frame comes first.
        let mut head = vec![
            0xFF, 0xD8, 0xFF, 0xC4, 0x00, 0x07, 0x08, 0x7F, 0xFF, 0x7F, 0xFF,
        ];
        head.extend(&jpeg_head(32, 16, 0)[2..]);
        assert_eq!(jpeg_size(&head), Some((32, 16)));
    }

    #[test]
    fn jpeg_size_refuses_what_is_not_a_jpeg_header() {
        let good = jpeg_head(10, 10, 4);
        assert_eq!(jpeg_size(&good), Some((10, 10)));
        // Every truncation, including those inside the frame header.
        for end in 0..good.len() {
            assert_eq!(jpeg_size(&good[..end]), None, "cut at {end}");
        }
        // A PNG.
        assert_eq!(jpeg_size(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"), None);
        // A segment length that runs past the end, and one too short to be a length.
        let mut long = good.clone();
        long[4..6].copy_from_slice(&[0xFF, 0xFF]);
        assert_eq!(jpeg_size(&long), None);
        let mut short = good.clone();
        short[4..6].copy_from_slice(&[0x00, 0x01]);
        assert_eq!(jpeg_size(&short), None);
        // The scan starts before any frame header.
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]), None);
        // Something else where a marker should be.
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0x00, 0xC0]), None);
    }

    #[test]
    fn a_snapshot_fits_its_view_at_the_device_scale() {
        let view = area(248, 8, 810, 650);
        // 810 x 1.5 = 1215, 650 x 1.5 = 975.
        assert!(snapshot_fits((1215, 975), &view, 1.5));
        // One pixel of rounding either way.
        assert!(snapshot_fits((1216, 974), &view, 1.5));
        assert!(!snapshot_fits((1217, 975), &view, 1.5));
        // At scale 1 a snapshot of the scaled size is wrong.
        assert!(!snapshot_fits((1215, 975), &view, 1.0));
        assert!(snapshot_fits((810, 650), &view, 1.0));
    }

    #[test]
    fn areas_that_only_touch_do_not_intersect() {
        assert_eq!(area(0, 0, 10, 10).intersect(&area(10, 0, 10, 10)), None);
        assert_eq!(
            area(0, 0, 10, 10).intersect(&area(5, 5, 10, 10)),
            Some(area(5, 5, 5, 5))
        );
    }

    #[test]
    fn a_plugin_modal_is_centred_at_its_size_and_clamped_to_the_window() {
        use ipc::request::ModalSize;
        // Room enough: the size's width, the measured height, centred.
        assert_eq!(
            place_modal(ModalSize::Small, 200, (1400, 900)),
            area(540, 350, 320, 200)
        );
        // Taller content than the size allows scrolls inside.
        assert_eq!(
            place_modal(ModalSize::Medium, 900, (1400, 900)),
            area(460, 210, 480, 480)
        );
        // A small window: 48 DIP stay free on each side.
        assert_eq!(
            place_modal(ModalSize::Large, 700, (600, 500)),
            area(48, 48, 504, 404)
        );
        // A window smaller than the margins leaves nothing, never a negative size.
        let tiny = place_modal(ModalSize::Large, 700, (80, 60));
        assert_eq!((tiny.width, tiny.height), (0, 0));
    }
}
