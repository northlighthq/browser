//! Regions of the window that F6 and Shift+F6 move the keyboard focus between, and
//! their order.
//!
//! Which regions are open is known in two places: the UI page knows its own (the
//! address bar, the tab list, an open sheet, the find bar) and where its focus is; the
//! browser knows whether a page is shown, whether the developer tools are docked and
//! which view has the focus. The UI page reports its part, the browser adds its own and
//! decides here, so the order is the same whichever view the key was pressed in.

use serde::{Deserialize, Serialize};

/// A region the focus can be moved to, in the order F6 visits them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Region {
    AddressBar,
    TabList,
    /// The sheet open in the sidebar (downloads, history, tab search, workspaces).
    Sheet,
    FindBar,
    /// The developer tools docked beside the page.
    Dock,
    Page,
}

impl Region {
    /// Every region in F6 order. The page comes last, so F6 pressed in a page moves to
    /// the address bar first, as in other browsers.
    pub const ORDER: [Region; 6] = [
        Region::AddressBar,
        Region::TabList,
        Region::Sheet,
        Region::FindBar,
        Region::Dock,
        Region::Page,
    ];

    /// Whether the UI page draws this region (and reports whether it is open).
    pub fn in_ui_page(self) -> bool {
        !matches!(self, Region::Dock | Region::Page)
    }
}

/// The region after `current` among the `open` ones (`forward`), or before it, wrapping
/// around. Without a current region (the focus is elsewhere, the settings for
/// instance), F6 goes to the first open region and Shift+F6 to the last. A current
/// region that is not open counts from its place in the order. `None` when no region
/// is open, or when the only one is the current one.
pub fn next(open: &[Region], current: Option<Region>, forward: bool) -> Option<Region> {
    let ordered: Vec<Region> = Region::ORDER
        .into_iter()
        .filter(|r| open.contains(r))
        .collect();
    let Some(current) = current else {
        return if forward {
            ordered.first().copied()
        } else {
            ordered.last().copied()
        };
    };
    let place = |r: Region| Region::ORDER.iter().position(|o| *o == r).unwrap_or(0);
    let here = place(current);
    let found = if forward {
        ordered
            .iter()
            .find(|r| place(**r) > here)
            .or(ordered.first())
    } else {
        ordered
            .iter()
            .rev()
            .find(|r| place(**r) < here)
            .or(ordered.last())
    };
    found.copied().filter(|r| *r != current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Region::*;

    #[test]
    fn f6_from_a_page_goes_to_the_address_bar_then_the_tab_list_then_back() {
        let open = [Page, TabList, AddressBar];
        assert_eq!(next(&open, Some(Page), true), Some(AddressBar));
        assert_eq!(next(&open, Some(AddressBar), true), Some(TabList));
        assert_eq!(next(&open, Some(TabList), true), Some(Page));
    }

    #[test]
    fn shift_f6_visits_the_same_regions_backwards() {
        let open = [AddressBar, TabList, Sheet, FindBar, Dock, Page];
        let mut forward = vec![];
        let mut at = Page;
        for _ in 0..open.len() {
            at = next(&open, Some(at), true).unwrap();
            forward.push(at);
        }
        assert_eq!(forward, [AddressBar, TabList, Sheet, FindBar, Dock, Page]);
        let mut backward = vec![];
        for _ in 0..open.len() {
            at = next(&open, Some(at), false).unwrap();
            backward.push(at);
        }
        assert_eq!(backward, [Dock, FindBar, Sheet, TabList, AddressBar, Page]);
    }

    #[test]
    fn closed_regions_are_skipped_whatever_order_they_are_reported_in() {
        let open = [Page, FindBar, AddressBar];
        assert_eq!(next(&open, Some(AddressBar), true), Some(FindBar));
        assert_eq!(next(&open, Some(FindBar), true), Some(Page));
        assert_eq!(next(&open, Some(Page), false), Some(FindBar));
    }

    #[test]
    fn a_current_region_that_is_not_open_counts_from_its_place() {
        // The focus is in a sheet that is closing.
        let open = [AddressBar, TabList, Page];
        assert_eq!(next(&open, Some(Sheet), true), Some(Page));
        assert_eq!(next(&open, Some(Sheet), false), Some(TabList));
    }

    #[test]
    fn without_a_current_region_f6_starts_at_either_end() {
        let open = [Page, TabList, AddressBar];
        assert_eq!(next(&open, None, true), Some(AddressBar));
        assert_eq!(next(&open, None, false), Some(Page));
    }

    #[test]
    fn nothing_to_move_to_without_another_open_region() {
        assert_eq!(next(&[], None, true), None);
        assert_eq!(next(&[], Some(Page), true), None);
        assert_eq!(next(&[Page], Some(Page), true), None);
        assert_eq!(next(&[Page], Some(Page), false), None);
        assert_eq!(next(&[Page], None, false), Some(Page));
    }

    #[test]
    fn repeated_reports_change_nothing() {
        let open = [Page, Page, AddressBar, AddressBar];
        assert_eq!(next(&open, Some(Page), true), Some(AddressBar));
        assert_eq!(next(&open, Some(AddressBar), true), Some(Page));
    }

    #[test]
    fn only_the_dock_and_the_page_are_outside_the_ui_page() {
        for region in Region::ORDER {
            assert_eq!(region.in_ui_page(), !matches!(region, Dock | Page));
        }
    }
}
