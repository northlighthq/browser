//! The address-bar suggestions on the surface: placed below the address bar, over the page,
//! and given new snapshots when what they cover may have changed.

use super::*;

/// Shadow margins of the address-bar suggestions: none at the top, where the address
/// field is (a snapshot there would freeze the text being typed).
const DROPDOWN_SHADOW: surface::Margins = surface::Margins {
    top: 0,
    ..surface::SHADOW
};

/// Shows, resizes or hides the address-bar suggestions over the page, below the top
/// bar's address field (`area` in the top bar's document).
pub(in crate::shell) fn place_dropdown(area: Option<(i32, i32, i32, i32)>) -> Result<(), String> {
    let Some((x, y, width, height)) = area else {
        if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
            end_surface();
        }
        return Ok(());
    };
    const MAX: i32 = 100_000;
    if !(0..MAX).contains(&width) || !(0..MAX).contains(&height) || x.abs() > MAX || y.abs() > MAX {
        return Err("dropdown area out of range".to_string());
    }
    let found = with_shell(|s| {
        let bar = area_in_window(s, &View::from(s.top_bar.as_ref()?));
        Some((
            bar,
            window_size(s)?,
            s.surface_use
                .as_ref()
                .filter(|u| u.dropdown)
                .map(|u| u.token),
        ))
    });
    let Some((bar, window, current)) = found else {
        return Err("there is no top bar".to_string());
    };
    let list = surface::Area {
        x: bar.x + x,
        y: bar.y + y,
        width,
        height,
    };
    let cover = surface::cover(&[list], DROPDOWN_SHADOW, window).ok_or("the dropdown is empty")?;
    let token = match current {
        Some(token) => token,
        None => {
            if with_shell(|s| {
                s.menu.as_ref().is_some_and(|m| m.open) || s.card.as_ref().is_some_and(|c| c.open)
            }) {
                // A menu or card is on the surface; the suggestions wait for it to close.
                return Ok(());
            }
            let token = with_shell(|s| {
                s.next_menu = s.next_menu.wrapping_add(1);
                s.next_menu
            });
            // Everything below the address field down to the window's bottom: the
            // suggestions grow and shrink as the user types, and are drawn again from
            // these snapshots.
            let reach = surface::Area {
                x: cover.x,
                y: cover.y,
                width: cover.width,
                height: window.1 - cover.y,
            };
            if !begin_surface(token, true, true, reach) {
                return Err("the menu surface is not available".to_string());
            }
            token
        }
    };
    let panel = UiPanel {
        path: Vec::new(),
        x: list.x - cover.x,
        y: list.y - cover.y,
        width: list.width,
        height: list.height,
        from_right: false,
        from_bottom: false,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Takes new snapshots under the suggestions, when what they cover may have changed (a
/// page loaded, another tab, a new window size).
pub(in crate::shell) fn refresh_dropdown() {
    let current = with_shell(|s| {
        let usage = s.surface_use.as_ref().filter(|u| u.dropdown)?;
        Some((
            usage.token,
            usage.cover?,
            usage.panels.clone(),
            window_size(s)?,
        ))
    });
    let Some((token, cover, panels, window)) = current else {
        return;
    };
    let reach = surface::Area {
        height: window.1 - cover.y,
        ..cover
    };
    // The suggestions stay on screen while the new snapshots come.
    if begin_surface(token, true, true, reach) {
        place_surface(token, cover, panels);
    }
}
