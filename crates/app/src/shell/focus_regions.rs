//! F6 and Shift+F6: the keyboard focus moves between the window's regions (see
//! `regions`). The browser knows which view has the focus, the dock and the page; the
//! UI page knows its own regions and where its focus is among them. So the browser asks
//! the UI page first (`regions` message) and decides when it answers
//! (`Command::CycleRegions`).

use super::*;

/// The view that had the keyboard focus when F6 was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusedView {
    /// A page shown in the window (the active tab, or the other one of a split view).
    Page,
    /// The developer tools docked beside the page.
    Dock,
    /// The UI page, the top bar, or nothing the browser can name.
    Interface,
}

/// The view of window `w` that has the keyboard focus. The views are taken out of the
/// state first: `has_focus` is a CEF call.
fn focused_view(w: WindowId) -> FocusedView {
    let (pages, dock) = with_shell(|s| {
        let win = s.win(w);
        let shown = [win.tabs.active(), win.split];
        let pages: Vec<BrowserView> = shown
            .iter()
            .flatten()
            .filter_map(|t| s.entries.get(t)?.view.clone())
            .collect();
        let dock = win
            .tabs
            .active()
            .and_then(|t| s.entries.get(&t)?.devtools.clone())
            .filter(|_| win.dock.open);
        (pages, dock)
    });
    if pages.iter().any(|v| View::from(v).has_focus() == 1) {
        FocusedView::Page
    } else if dock.is_some_and(|v| View::from(&v).has_focus() == 1) {
        FocusedView::Dock
    } else {
        FocusedView::Interface
    }
}

/// F6 (`forward`) or Shift+F6: asks the UI page where its focus is and which of its
/// regions are open; [`cycle_regions`] moves the focus when it answers.
pub(super) fn ask_regions(w: WindowId, forward: bool) -> Result<(), String> {
    let from = focused_view(w);
    let subscriber = with_shell(|s| {
        s.win_mut(w).region_from = Some(from);
        s.win(w).subscriber.clone()
    })
    .ok_or("the interface is not ready")?;
    let message = serde_json::json!({
        "type": "regions",
        "forward": forward,
        "interface": from == FocusedView::Interface,
    });
    send(&subscriber, &message.to_string());
    Ok(())
}

/// The UI page's answer to [`ask_regions`]: its focused region (`current`) and its open
/// regions. The browser adds the page (unless the settings cover it) and the dock, and
/// moves the focus to the next region.
pub(super) fn cycle_regions(
    w: WindowId,
    forward: bool,
    current: Option<Region>,
    open: Vec<Region>,
) -> Result<(), String> {
    let (from, page, dock) = with_shell(|s| {
        let win = s.win_mut(w);
        let from = win.region_from.take();
        let page = win.tabs.active().is_some() && !win.settings_open;
        (from, page, win.dock.open && page)
    });
    // An answer without a question (a stale or repeated one) moves nothing.
    let Some(from) = from else {
        return Ok(());
    };
    let mut regions: Vec<Region> = open.into_iter().filter(|r| r.in_ui_page()).collect();
    regions.extend(dock.then_some(Region::Dock));
    regions.extend(page.then_some(Region::Page));
    let current = match from {
        FocusedView::Page => Some(Region::Page),
        FocusedView::Dock => Some(Region::Dock),
        FocusedView::Interface => current.filter(|r| r.in_ui_page()),
    };
    match regions::next(&regions, current, forward) {
        Some(region) => focus_region(w, region),
        None => Ok(()),
    }
}

/// Gives `region` of window `w` the keyboard focus.
fn focus_region(w: WindowId, region: Region) -> Result<(), String> {
    match region {
        Region::Page => {
            focus_active_tab(w);
            Ok(())
        }
        Region::Dock => {
            let view = with_shell(|s| {
                let tab = s.win(w).tabs.active()?;
                s.entries.get(&tab)?.devtools.clone()
            })
            .ok_or("the developer tools are not docked")?;
            View::from(&view).request_focus();
            Ok(())
        }
        Region::AddressBar => {
            focus_address_bar(w);
            Ok(())
        }
        Region::TabList | Region::Sheet | Region::FindBar => {
            let (view, subscriber) =
                with_shell(|s| (s.win(w).ui_view.clone(), s.win(w).subscriber.clone()));
            let view = view.ok_or("the interface is not ready")?;
            View::from(&view).request_focus();
            if let Some(subscriber) = subscriber {
                let message = serde_json::json!({ "type": "focus-region", "region": region });
                send(&subscriber, &message.to_string());
            }
            Ok(())
        }
    }
}
