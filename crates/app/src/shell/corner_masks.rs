//! Rounded page corners: one overlay per corner showing an image in the window colour
//! (see `corners`).
//!
//! Chromium hit-tests every overlay on each pointer motion, so each mask is a single
//! image in a label button rather than many small views, and the buttons themselves are
//! never kept in the shell state (only their overlay controllers are).

use super::*;

/// Corner radius of the page area, in DIP.
pub(super) const PAGE_RADIUS: i32 = 10;
/// Width of the frame around each page, in DIP (`tab_views::frame_page`).
pub(super) const PAGE_EDGE: i32 = 1;

/// One rounded corner of a page, an image in the window colour drawn over the page.
#[derive(Clone)]
pub(super) struct CornerMask {
    /// Which page it rounds: 0 the left (or only) one, 1 the right one in split view.
    page: usize,
    pub(super) corner: Corner,
    /// Its contents are the label button showing the image. The button is not kept here:
    /// the view tree owns it, and a reference released after CEF shut down would
    /// destroy the view then and crash in Chromium's accessibility code.
    pub(super) overlay: OverlayController,
}

/// Scale factors the corner images are drawn for; CEF picks the closest one.
const MASK_SCALES: [f32; 2] = [1.0, 2.0];

/// The side of a corner mask: a framed page's also covers its frame's corner.
fn mask_side(framed: bool) -> i32 {
    if framed {
        PAGE_RADIUS + PAGE_EDGE
    } else {
        PAGE_RADIUS
    }
}

/// The corner image for `corner` in the current window colour, with the page frame's
/// edge when `framed`, at every scale in `MASK_SCALES`, or `None` if CEF cannot build it.
fn corner_image(corner: Corner, framed: bool) -> Option<Image> {
    let image = image_create()?;
    let edge = if framed { PAGE_EDGE } else { 0 };
    for scale in MASK_SCALES {
        // The sides are small positive constants, so the scaled sizes fit in usize.
        let size = (mask_side(framed) as f32 * scale).round() as usize;
        let edge = (edge as f32 * scale).round() as usize;
        let pixels = corners::framed_mask_pixels(size, edge, corner, background(), page_edge());
        // `size` is at most 2 * PAGE_RADIUS, so it fits in i32.
        let side = size as i32;
        if image.add_bitmap(
            scale,
            side,
            side,
            ColorType::RGBA_8888,
            AlphaType::POSTMULTIPLIED,
            Some(&pixels),
        ) == 0
        {
            return None;
        }
    }
    Some(image)
}

/// Repaints the mask in `overlay` (a page's or the dock's) in the current window colour.
pub(super) fn repaint_mask(overlay: &OverlayController, corner: Corner, framed: bool) {
    let button = overlay.contents_view().and_then(|v| v.as_button());
    if let Some(button) = button.and_then(|b| b.as_label_button()) {
        paint_corner(&button, corner, framed);
    }
}

/// Shows `corner`'s image in the current window colour in every state of `button`, so
/// hovering or pressing the mask does not change it.
pub(super) fn paint_corner(button: &LabelButton, corner: Corner, framed: bool) {
    let Some(mut image) = corner_image(corner, framed) else {
        eprintln!("warning: cannot build a page corner image; the corner stays as it was");
        return;
    };
    for state in [
        ButtonState::NORMAL,
        ButtonState::HOVERED,
        ButtonState::PRESSED,
        ButtonState::DISABLED,
    ] {
        button.set_image(state, Some(&mut image));
    }
}

/// Covers each page corner with one overlay showing a corner image in the window colour
/// (see `corners`). A label button is the only CEF view that shows an image. Its
/// transparent part still takes the clicks on those few page pixels.
pub(super) fn add_corner_masks(w: WindowId, window: &mut Window) -> Result<(), String> {
    let mut masks = Vec::new();
    // One set per page: split view shows two.
    for (page, corner) in (0..2).flat_map(|page| {
        [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ]
        .map(|corner| (page, corner))
    }) {
        masks.push(CornerMask {
            page,
            corner,
            overlay: add_corner_mask(window, corner, true)?,
        });
    }
    // The bottom corners of the dock's DevTools.
    let mut dock_masks = Vec::new();
    if with_shell(|s| s.win(w).dock.panel.is_some()) {
        for corner in [Corner::BottomLeft, Corner::BottomRight] {
            let overlay = add_corner_mask(window, corner, false)?;
            overlay.set_visible(0);
            dock_masks.push((corner, overlay));
        }
    }
    let content = with_window(w, |win| {
        win.corner_masks = masks;
        win.dock.masks = dock_masks;
        win.content.clone()
    });
    if content.flatten().is_some() {
        place_corner_masks(w);
    }
    Ok(())
}

/// Adds the overlay of one corner mask, a label button showing the corner's image.
fn add_corner_mask(
    window: &mut Window,
    corner: Corner,
    framed: bool,
) -> Result<OverlayController, String> {
    let mut delegate = CornerButtonDelegate::new(corner, framed);
    let button =
        label_button_create(Some(&mut delegate), None).ok_or("cannot create a corner mask")?;
    let side = Size {
        width: mask_side(framed),
        height: mask_side(framed),
    };
    button.set_minimum_size(Some(&side));
    button.set_maximum_size(Some(&side));
    button.set_ink_drop_enabled(0);
    let mut view = View::from(&button);
    // No border: the image must fill the overlay exactly.
    view.set_insets(Some(&Insets::default()));
    view.set_focusable(0);
    paint_corner(&button, corner, framed);
    window
        .add_overlay_view(Some(&mut view), DockingMode::CUSTOM, 0)
        .ok_or_else(|| "cannot add a corner overlay".to_string())
}

/// Moves the corner masks onto the corners of the page. Overlays are positioned in
/// window coordinates; the content panel's offset in the window is taken from screen
/// coordinates (`convert_point_to_window` reports (0, 0) for it in CEF 158).
pub(super) fn place_corner_masks(w: WindowId) {
    let (masks, window, peek) = with_shell(|s| {
        let win = s.win(w);
        // The corners on the sidebar's side, which the peeking sidebar covers.
        let peek = (win.peek_shown > 0.0 || win.sidebar_peek).then(|| sidebar_side_shown(s, w));
        (win.corner_masks.clone(), win.window.clone(), peek)
    });
    let Some(window) = window else {
        return;
    };
    let origin = client_origin(&window);
    // Each visible page, left to right, in window coordinates.
    // A page in fullscreen has square corners (see `fullscreen`).
    let fullscreen = with_shell(|s| s.win(w).fullscreen.is_some());
    let mut pages: Vec<Rect> = visible_pages(w)
        .iter()
        .filter(|_| !fullscreen)
        .map(|v| {
            let b = v.bounds_in_screen();
            Rect {
                x: b.x - origin.x,
                y: b.y - origin.y,
                ..b
            }
        })
        .collect();
    pages.sort_by_key(|r| r.x);
    let last = pages.len().saturating_sub(1);
    for mask in masks {
        let covered = match peek {
            Some(SidebarSide::Left) => {
                mask.page == 0 && matches!(mask.corner, Corner::TopLeft | Corner::BottomLeft)
            }
            Some(SidebarSide::Right) => {
                mask.page == last && matches!(mask.corner, Corner::TopRight | Corner::BottomRight)
            }
            None => false,
        };
        let page = pages.get(mask.page).filter(|_| !covered);
        let Some(page) = page else {
            mask.overlay.set_visible(0);
            continue;
        };
        // The page's frame, around it.
        let area = corners::Area {
            x: page.x - PAGE_EDGE,
            y: page.y - PAGE_EDGE,
            width: page.width + 2 * PAGE_EDGE,
            height: page.height + 2 * PAGE_EDGE,
        };
        let side = mask_side(true);
        let (x, y) = corners::mask_origin(mask.corner, area, side);
        mask.overlay.set_bounds(Some(&Rect {
            x,
            y,
            width: side,
            height: side,
        }));
        mask.overlay.set_visible(1);
    }
}

// A page corner mask; its image is redrawn in the window colour on CEF theme changes.
wrap_button_delegate! {
    struct CornerButtonDelegate {
        corner: Corner,
        // A page's mask, which draws the page frame's corner; the dock's has no frame.
        framed: bool,
    }

    impl ViewDelegate {
        // See `MainWindowDelegate::on_theme_changed`.
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(button) = view.and_then(|v| v.as_button()).and_then(|b| b.as_label_button()) {
                paint_corner(&button, self.corner, self.framed);
            }
        }
    }

    impl ButtonDelegate {}
}
