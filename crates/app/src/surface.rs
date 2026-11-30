//! Placement of menus and dropdowns on the surface over the window.
//!
//! The UI page draws menus on a popup of its own that the browser keeps in an overlay
//! over the window (see `adopt_surface` in `shell.rs`). A browser view cannot be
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

/// Margin kept between a menu and the window's edges, in DIP; `EDGE` in `ui/src/menu.tsx`.
pub const EDGE: i32 = 6;

/// How far a panel's shadow reaches past each side, in DIP: the menu's
/// `box-shadow: 0 14px 36px` in `ui/src/styles.css` blurs 36 DIP around the panel,
/// moved 14 DIP down. Outside this margin the shadow is invisible.
pub const SHADOW: Margins = Margins {
    left: 36,
    top: 22,
    right: 36,
    bottom: 50,
};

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
    // Submenus overlap their parent by 4 DIP and line up with the row's text.
    let mut x = parent.right() - 4;
    let mut y = EDGE.max((row_top - 4).min(window_height - EDGE - height));
    let mut from_right = false;
    let mut from_bottom = false;
    if x + width > window_width - EDGE && parent.x - width + 4 >= EDGE {
        x = parent.x - width + 4;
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

/// Places a card of `width` x `height` below the address field at `field`, lined up
/// with one of its edges: its left edge (`from_right` false), or its right edge, which
/// suits an icon at the field's right end. When that edge does not leave room for the
/// card, the other edge is used, and failing both the card is moved to fit the window.
/// It moves up only when the window is shorter than the card.
pub fn place_card(
    field: Area,
    from_right: bool,
    (width, height): (i32, i32),
    window: (i32, i32),
) -> Placed {
    let (window_width, window_height) = window;
    let fits = |x: i32| x >= EDGE && x + width <= window_width - EDGE;
    let left = field.x;
    let right = field.right() - width;
    let (x, grows_from_right) = match (from_right, fits(left), fits(right)) {
        (true, _, true) => (right, true),
        (false, true, _) => (left, false),
        (true, true, false) => (left, false),
        (false, false, true) => (right, true),
        // Neither edge: as close to the field as the window allows.
        _ => (EDGE.max(left.min(window_width - EDGE - width)), from_right),
    };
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
        from_right: grows_from_right,
        from_bottom: false,
    }
}

/// The tallest a card opened below the address field at `field` may be: down to the
/// window's bottom margin, but never less than a usable minimum.
pub fn card_max_height(field: Area, window: (i32, i32)) -> i32 {
    (window.1 - EDGE - field.bottom() - CARD_GAP).max(CARD_MIN_HEIGHT)
}

/// The overlay that shows `panels`: their union grown by `margins` (the shadow),
/// within the window. `None` without panels.
pub fn cover(panels: &[Area], margins: Margins, window: (i32, i32)) -> Option<Area> {
    let union = panels.iter().copied().reduce(|a, b| a.union(&b))?;
    let grown = Area {
        x: union.x - margins.left,
        y: union.y - margins.top,
        width: union.width + margins.left + margins.right,
        height: union.height + margins.top + margins.bottom,
    };
    grown.intersect(&Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    })
}

/// Size of a PNG from its header (the IHDR chunk), or `None` if it is not one.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if png.len() < 24 || &png[..8] != SIGNATURE || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((width, height))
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
        // Overlaps the parent by 4, starts 4 above the row.
        assert_eq!(placed.area, area(296, 156, 180, 120));
        assert!(!placed.from_right);
    }

    #[test]
    fn a_submenu_without_room_on_the_right_opens_on_the_left() {
        let parent = area(700, 100, 200, 300);
        let placed = place_sub(parent, (160, 190), (180, 120), WINDOW);
        // 700 - 180 + 4
        assert_eq!(placed.area.x, 524);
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

    #[test]
    fn a_card_lines_up_with_the_left_edge_of_the_address_field() {
        let field = area(8, 140, 232, 34);
        let placed = place_card(field, false, (344, 400), WINDOW);
        // 140 + 34 + 6
        assert_eq!(placed.area, area(8, 180, 344, 400));
        assert!(!placed.from_right);
    }

    #[test]
    fn a_card_from_the_right_end_lines_up_with_the_right_edge() {
        let field = area(300, 10, 500, 34);
        let placed = place_card(field, true, (344, 400), WINDOW);
        // 800 - 344
        assert_eq!(placed.area.x, 456);
        assert!(placed.from_right);
    }

    #[test]
    fn a_card_takes_the_other_edge_when_its_own_leaves_no_room() {
        // A narrow field in the sidebar: the right edge would put the card past the
        // window's left edge, so it lines up with the left edge instead.
        let sidebar = area(8, 140, 232, 34);
        let placed = place_card(sidebar, true, (344, 400), WINDOW);
        assert_eq!(placed.area.x, 8);
        assert!(!placed.from_right);
        // A field at the window's right end: the left edge leaves no room.
        let right = area(900, 10, 94, 34);
        let placed = place_card(right, false, (344, 400), WINDOW);
        assert_eq!(placed.area.x, 994 - 344);
        assert!(placed.from_right);
    }

    #[test]
    fn a_card_wider_than_the_room_on_both_sides_is_moved_to_fit() {
        let narrow = (400, 700);
        let placed = place_card(area(100, 10, 120, 34), false, (344, 400), narrow);
        // min(100, 400 - 6 - 344) = 50
        assert_eq!(placed.area.x, 50);
        let tiny = place_card(area(100, 10, 120, 34), false, (344, 400), (300, 700));
        assert_eq!(tiny.area.x, EDGE);
    }

    #[test]
    fn a_card_taller_than_the_room_below_moves_up_only_as_far_as_needed() {
        let placed = place_card(area(8, 400, 232, 24), false, (344, 400), WINDOW);
        // 700 - 6 - 400
        assert_eq!(placed.area.y, 294);
        let huge = place_card(area(8, 400, 232, 24), false, (344, 5000), WINDOW);
        assert_eq!(huge.area.y, EDGE);
    }

    #[test]
    fn a_card_is_as_tall_as_the_room_below_the_field_with_a_minimum() {
        // 700 - 6 - 44 - 6
        assert_eq!(card_max_height(area(8, 20, 232, 24), WINDOW), 644);
        assert_eq!(card_max_height(area(8, 680, 232, 24), WINDOW), 120);
    }

    #[test]
    fn the_cover_holds_every_panel_and_its_shadow() {
        let panels = [area(100, 100, 200, 300), area(296, 156, 180, 120)];
        let cover = cover(&panels, SHADOW, WINDOW).unwrap();
        assert_eq!(cover, area(64, 78, 448, 372));
    }

    #[test]
    fn the_cover_stops_at_the_window_edges() {
        let panels = [area(6, 6, 200, 680)];
        let cover = cover(&panels, SHADOW, WINDOW).unwrap();
        assert_eq!(cover, area(0, 0, 242, 700));
    }

    #[test]
    fn no_panels_need_no_cover() {
        assert_eq!(cover(&[], SHADOW, WINDOW), None);
    }

    /// The first 24 bytes of a PNG of `width` x `height`.
    fn png_head(width: u32, height: u32) -> Vec<u8> {
        let mut head = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        head.extend(width.to_be_bytes());
        head.extend(height.to_be_bytes());
        head
    }

    #[test]
    fn png_size_reads_the_header() {
        assert_eq!(png_size(&png_head(1215, 975)), Some((1215, 975)));
    }

    #[test]
    fn png_size_refuses_what_is_not_a_png_header() {
        // Truncated.
        assert_eq!(png_size(&png_head(10, 10)[..23]), None);
        assert_eq!(png_size(&[]), None);
        // Wrong signature.
        let mut wrong = png_head(10, 10);
        wrong[1] = b'J';
        assert_eq!(png_size(&wrong), None);
        // Another chunk first.
        let mut chunk = png_head(10, 10);
        chunk[12..16].copy_from_slice(b"IDAT");
        assert_eq!(png_size(&chunk), None);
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
}
