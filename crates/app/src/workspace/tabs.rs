//! Tab order and selection, independent of CEF.

use crate::workspace::spaces::GroupId;
use serde::Deserialize;

pub type TabId = u32;

/// Ordered tab list with an optional active tab.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TabList {
    order: Vec<TabId>,
    active: Option<TabId>,
}

impl TabList {
    pub fn ids(&self) -> &[TabId] {
        &self.order
    }

    pub fn active(&self) -> Option<TabId> {
        self.active
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Inserts a tab right after the active one (or at the end) and returns whether it was added.
    pub fn add(&mut self, id: TabId) -> bool {
        if self.order.contains(&id) {
            return false;
        }
        let index = self
            .active
            .and_then(|a| self.order.iter().position(|&t| t == a))
            .map_or(self.order.len(), |i| i + 1);
        self.order.insert(index, id);
        if self.active.is_none() {
            self.active = Some(id);
        }
        true
    }

    /// Makes `id` the active tab. Returns `false` if it does not exist.
    pub fn activate(&mut self, id: TabId) -> bool {
        if self.order.contains(&id) {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    /// Removes a tab. If it was active, the tab to its right (or else left) becomes active.
    pub fn remove(&mut self, id: TabId) -> bool {
        let Some(index) = self.order.iter().position(|&t| t == id) else {
            return false;
        };
        self.order.remove(index);
        if self.active == Some(id) {
            self.active = self
                .order
                .get(index)
                .or_else(|| index.checked_sub(1).and_then(|i| self.order.get(i)))
                .copied();
        }
        true
    }

    /// Moves `id` to just before `before`, or to the end when `before` is `None`. The
    /// active tab does not change. Returns `false`, changing nothing, if `id` or `before`
    /// does not exist or they are the same tab.
    pub fn move_before(&mut self, id: TabId, before: Option<TabId>) -> bool {
        if before == Some(id)
            || !self.order.contains(&id)
            || before.is_some_and(|b| !self.order.contains(&b))
        {
            return false;
        }
        self.order.retain(|&t| t != id);
        let index = before
            .and_then(|b| self.order.iter().position(|&t| t == b))
            .unwrap_or(self.order.len());
        self.order.insert(index, id);
        true
    }

    /// Replaces the order with `order`, which must hold exactly the same tabs. The
    /// active tab does not change. Returns `false`, changing nothing, otherwise.
    pub fn reorder(&mut self, order: Vec<TabId>) -> bool {
        let mut old = self.order.clone();
        let mut new = order.clone();
        old.sort_unstable();
        new.sort_unstable();
        if old != new {
            return false;
        }
        self.order = order;
        true
    }
}

/// The tab at `index` (0-based) of `ids`, or the last one for `None`, as Ctrl+1 to
/// Ctrl+8 and Ctrl+9 pick them; `None` when there is no such tab.
pub fn at_position(ids: &[TabId], index: Option<usize>) -> Option<TabId> {
    match index {
        Some(i) => ids.get(i).copied(),
        None => ids.last().copied(),
    }
}

/// The tab `step` places after (`1`) or before (`-1`) `current` in `ids`, wrapping
/// around; `None` when `ids` is empty. A `current` not in `ids` steps from its start.
/// Used to cycle through the tabs of one workspace.
pub fn step_in(ids: &[TabId], current: Option<TabId>, step: isize) -> Option<TabId> {
    if ids.is_empty() {
        return None;
    }
    let len = ids.len() as isize;
    let next = match current.and_then(|c| ids.iter().position(|&t| t == c)) {
        Some(i) => (i as isize + step).rem_euclid(len),
        None => 0,
    };
    Some(ids[next as usize])
}

/// Longest workspace name kept, in characters.
pub const MAX_WORKSPACE_NAME: usize = 32;

/// Cleans a workspace name typed by the user: control characters removed, whitespace
/// collapsed, cut to `MAX_WORKSPACE_NAME` characters. `None` when nothing is left.
pub fn workspace_name(input: &str) -> Option<String> {
    let cleaned: String = input
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_WORKSPACE_NAME)
        .collect();
    let cleaned = cleaned.trim_end().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// How many closed tabs Ctrl+Shift+T can bring back.
pub const MAX_CLOSED: usize = 25;

/// Records the URL of a closed tab for reopening, with what else reopening needs
/// (`extra`, the tab's session). Blank tabs and internal pages are not worth reopening;
/// the oldest entry is dropped beyond `MAX_CLOSED`.
pub fn remember_closed<T>(closed: &mut Vec<(String, T)>, url: &str, extra: T) {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) {
        return;
    }
    closed.push((url.to_string(), extra));
    if closed.len() > MAX_CLOSED {
        closed.remove(0);
    }
}

/// Whether every pinned tab comes before every unpinned one, given each tab's pinned
/// flag in list order. The UI lists pinned tabs first, so moves must keep this.
pub fn pinned_first(pinned: &[bool]) -> bool {
    pinned.windows(2).all(|w| w[0] || !w[1])
}

/// Most tabs one command may name (a dropped stack, a selection): far more than a
/// sidebar holds, small enough that a forged command cannot make the browser loop for
/// long.
pub const MAX_STACK: usize = 1000;

/// How a click on a tab changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    /// Ctrl+click: the tab joins the selection or leaves it.
    Toggle,
    /// Shift+click: the tabs shown from the anchor to the clicked tab.
    Range,
}

/// Tabs selected together in the sidebar, which drags, menus and Ctrl+W act on as one.
///
/// A selection holds two tabs or more, in the order they were picked (a range in list
/// order); it ends when it would hold one. The anchor is where the next range starts:
/// the tab Ctrl+clicked or shown last (a plain click shows the tab it is on).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Selection {
    ids: Vec<TabId>,
    anchor: Option<TabId>,
}

impl Selection {
    pub fn ids(&self) -> &[TabId] {
        &self.ids
    }

    pub fn clear(&mut self) {
        self.ids.clear();
    }

    /// Applies a click on `id` with `mode`. `shown` lists the tabs the sidebar shows, in
    /// its order (see [`shown_order`]); `active` is the tab on screen. The first Ctrl+click
    /// also selects the active tab, so it starts the selection; a range starts at the
    /// anchor, or at the active tab when the anchor is not shown. A tab that is not shown
    /// changes nothing.
    pub fn click(&mut self, id: TabId, mode: SelectMode, shown: &[TabId], active: Option<TabId>) {
        let Some(to) = shown.iter().position(|&t| t == id) else {
            return;
        };
        match mode {
            SelectMode::Toggle => {
                if self.ids.is_empty()
                    && let Some(a) = active.filter(|&a| a != id && shown.contains(&a))
                {
                    self.ids.push(a);
                }
                match self.ids.iter().position(|&t| t == id) {
                    Some(i) => {
                        self.ids.remove(i);
                    }
                    None => self.ids.push(id),
                }
            }
            SelectMode::Range => {
                let anchor = self
                    .anchor
                    .filter(|a| shown.contains(a))
                    .or(active.filter(|a| shown.contains(a)))
                    .unwrap_or(id);
                let from = shown.iter().position(|&t| t == anchor).unwrap_or(to);
                self.ids = shown[from.min(to)..=from.max(to)].to_vec();
                // The anchor stays where it was, so the next Shift+click redraws the range.
                self.anchor = Some(anchor);
                self.end_if_single();
                return;
            }
        }
        self.anchor = Some(id);
        self.end_if_single();
    }

    /// Tab `id` became the active tab: a selection it is not part of ends, and the
    /// next range starts at it.
    pub fn activated(&mut self, id: TabId) {
        if !self.ids.contains(&id) {
            self.ids.clear();
        }
        self.anchor = Some(id);
    }

    /// Keeps only the tabs `keep` accepts (still open, in the workspace on screen); a
    /// selection left with one tab ends.
    pub fn retain(&mut self, keep: impl Fn(TabId) -> bool) {
        self.ids.retain(|&t| keep(t));
        self.end_if_single();
    }

    /// Makes `ids` (a dropped stack, in its order) the selection.
    pub fn set(&mut self, ids: &[TabId]) {
        self.ids = ids.to_vec();
        self.end_if_single();
    }

    /// The tabs an action on tab `id` applies to: the selection when `id` is part of
    /// it, otherwise `id` alone.
    pub fn targets(&self, id: TabId) -> Vec<TabId> {
        if self.ids.contains(&id) {
            self.ids.clone()
        } else {
            vec![id]
        }
    }

    fn end_if_single(&mut self) {
        if self.ids.len() < 2 {
            self.ids.clear();
        }
    }
}

/// The tabs of one workspace as the sidebar shows them, given each tab and its group
/// in list order: pinned tiles first (the list keeps them first), then the rows, where
/// a collapsed group shows only the active tab.
pub fn shown_order(
    tabs: &[(TabId, Option<GroupId>)],
    collapsed: impl Fn(GroupId) -> bool,
    active: Option<TabId>,
) -> Vec<TabId> {
    tabs.iter()
        .filter(|(id, group)| group.is_none_or(|g| !collapsed(g)) || active == Some(*id))
        .map(|(id, _)| *id)
        .collect()
}

/// Where a dropped stack lands: just before `before` (`None`: the end), which cannot be
/// one of the stack's own tabs, so the first tab after it in `order` (the workspace's
/// tabs in list order) that the stack does not hold. Placing each tab of the stack
/// before this landmark, in turn, leaves the stack there in its own order.
pub fn stack_landmark(order: &[TabId], stack: &[TabId], before: Option<TabId>) -> Option<TabId> {
    let start = order.iter().position(|&t| Some(t) == before)?;
    order[start..].iter().copied().find(|t| !stack.contains(t))
}

/// The tab to show before the tabs `closing` close, so that closing them does not show
/// each of the others in turn (waking a sleeping one only to close it): the nearest tab
/// after the active one in `order` (the workspace's tabs) that stays open, else the
/// nearest before it. `None` when the active tab stays open or no tab does.
pub fn after_closing(order: &[TabId], closing: &[TabId], active: Option<TabId>) -> Option<TabId> {
    let active = active.filter(|a| closing.contains(a))?;
    let at = order.iter().position(|&t| t == active)?;
    let stays = |t: &&TabId| !closing.contains(t);
    order[at..]
        .iter()
        .find(stays)
        .or_else(|| order[..at].iter().rev().find(stays))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_picks_that_tab_and_none_the_last() {
        let ids = [4, 7, 9];
        assert_eq!(at_position(&ids, Some(0)), Some(4));
        assert_eq!(at_position(&ids, Some(2)), Some(9));
        assert_eq!(at_position(&ids, Some(3)), None);
        assert_eq!(at_position(&ids, None), Some(9));
        assert_eq!(at_position(&[], None), None);
    }

    fn list(ids: &[TabId], active: TabId) -> TabList {
        let mut l = TabList::default();
        for &id in ids {
            l.add(id);
            l.activate(id);
        }
        l.activate(active);
        l
    }

    #[test]
    fn first_tab_becomes_active() {
        let mut l = TabList::default();
        assert!(l.add(7));
        assert_eq!(l.active(), Some(7));
    }

    #[test]
    fn new_tabs_open_next_to_active() {
        let mut l = list(&[1, 2, 3], 1);
        l.add(4);
        assert_eq!(l.ids(), &[1, 4, 2, 3]);
        assert_eq!(l.active(), Some(1));
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let mut l = list(&[1], 1);
        assert!(!l.add(1));
        assert_eq!(l.ids(), &[1]);
    }

    #[test]
    fn closing_active_selects_right_neighbour() {
        let mut l = list(&[1, 2, 3], 2);
        l.remove(2);
        assert_eq!(l.active(), Some(3));
    }

    #[test]
    fn closing_last_active_selects_left_neighbour() {
        let mut l = list(&[1, 2, 3], 3);
        l.remove(3);
        assert_eq!(l.active(), Some(2));
    }

    #[test]
    fn closing_inactive_keeps_selection() {
        let mut l = list(&[1, 2, 3], 1);
        l.remove(3);
        assert_eq!(l.active(), Some(1));
    }

    #[test]
    fn closing_only_tab_leaves_none() {
        let mut l = list(&[1], 1);
        l.remove(1);
        assert!(l.is_empty());
        assert_eq!(l.active(), None);
    }

    #[test]
    fn unknown_ids_are_ignored() {
        let mut l = list(&[1], 1);
        assert!(!l.remove(9));
        assert!(!l.activate(9));
        assert_eq!(l.active(), Some(1));
    }

    #[test]
    fn moving_before_a_tab_places_it_there() {
        let mut l = list(&[1, 2, 3, 4], 2);
        assert!(l.move_before(4, Some(2)));
        assert_eq!(l.ids(), &[1, 4, 2, 3]);
        assert!(l.move_before(1, Some(3)));
        assert_eq!(l.ids(), &[4, 2, 1, 3]);
        assert_eq!(l.active(), Some(2));
    }

    #[test]
    fn moving_without_a_target_sends_the_tab_to_the_end() {
        let mut l = list(&[1, 2, 3], 1);
        assert!(l.move_before(1, None));
        assert_eq!(l.ids(), &[2, 3, 1]);
    }

    #[test]
    fn invalid_moves_change_nothing() {
        let mut l = list(&[1, 2, 3], 1);
        assert!(!l.move_before(2, Some(2)));
        assert!(!l.move_before(9, Some(1)));
        assert!(!l.move_before(1, Some(9)));
        assert_eq!(l.ids(), &[1, 2, 3]);
    }

    #[test]
    fn moving_just_before_the_next_tab_keeps_the_order() {
        let mut l = list(&[1, 2, 3], 1);
        assert!(l.move_before(1, Some(2)));
        assert_eq!(l.ids(), &[1, 2, 3]);
    }

    #[test]
    fn reordering_takes_only_the_same_tabs_and_keeps_the_active_one() {
        let mut l = list(&[1, 2, 3], 2);
        assert!(l.reorder(vec![3, 1, 2]));
        assert_eq!(l.ids(), &[3, 1, 2]);
        assert_eq!(l.active(), Some(2));
        assert!(!l.reorder(vec![3, 1]), "a tab missing");
        assert!(!l.reorder(vec![3, 1, 2, 4]), "an unknown tab");
        assert!(!l.reorder(vec![3, 3, 1]), "a tab twice");
        assert_eq!(l.ids(), &[3, 1, 2]);
    }

    #[test]
    fn closed_tabs_keep_web_pages_only_and_drop_the_oldest() {
        let mut closed = Vec::new();
        for url in ["about:blank", "data:text/html,x", "javascript:1", ""] {
            remember_closed(&mut closed, url, 0);
        }
        assert!(closed.is_empty());
        for i in 0..=MAX_CLOSED {
            remember_closed(&mut closed, &format!("https://example.org/{i}"), i);
        }
        assert_eq!(closed.len(), MAX_CLOSED);
        assert_eq!(closed[0], ("https://example.org/1".to_string(), 1));
        assert_eq!(
            closed.last(),
            Some(&(format!("https://example.org/{MAX_CLOSED}"), MAX_CLOSED))
        );
    }

    #[test]
    fn stepping_within_a_subset_wraps_and_skips_other_tabs() {
        let ids = [2, 5, 9];
        assert_eq!(step_in(&ids, Some(5), 1), Some(9));
        assert_eq!(step_in(&ids, Some(9), 1), Some(2));
        assert_eq!(step_in(&ids, Some(2), -1), Some(9));
        assert_eq!(step_in(&ids, Some(7), 1), Some(2));
        assert_eq!(step_in(&[], Some(1), 1), None);
    }

    #[test]
    fn workspace_names_are_cleaned_and_bounded() {
        assert_eq!(workspace_name("  Work  "), Some("Work".into()));
        assert_eq!(workspace_name("a\n\tb\u{7}c"), Some("a b c".into()));
        assert_eq!(workspace_name("   "), None);
        assert_eq!(workspace_name("\u{1b}[31m"), Some("[31m".into()));
        let long = "x".repeat(100);
        assert_eq!(
            workspace_name(&long).map(|n| n.chars().count()),
            Some(MAX_WORKSPACE_NAME)
        );
        // Multi-byte characters are cut on character boundaries.
        let wide = "é".repeat(40);
        assert_eq!(
            workspace_name(&wide).map(|n| n.chars().count()),
            Some(MAX_WORKSPACE_NAME)
        );
    }

    #[test]
    fn pinned_tabs_must_lead_the_list() {
        assert!(pinned_first(&[]));
        assert!(pinned_first(&[true, true, false, false]));
        assert!(pinned_first(&[false, false]));
        assert!(pinned_first(&[true]));
        assert!(!pinned_first(&[false, true]));
        assert!(!pinned_first(&[true, false, true]));
    }

    use SelectMode::{Range, Toggle};

    /// Clicks in turn: with a mode, Ctrl or Shift held; with `None`, a plain click,
    /// which shows the tab (the page then ends the selection, see `clear`).
    fn clicked(
        clicks: &[(TabId, Option<SelectMode>)],
        shown: &[TabId],
        active: TabId,
    ) -> Selection {
        let mut s = Selection::default();
        let mut active = active;
        s.activated(active);
        for &(id, mode) in clicks {
            match mode {
                Some(mode) => s.click(id, mode, shown, Some(active)),
                None => {
                    active = id;
                    s.activated(id);
                    s.clear();
                }
            }
        }
        s
    }

    const CTRL: Option<SelectMode> = Some(Toggle);
    const SHIFT: Option<SelectMode> = Some(Range);
    const PLAIN: Option<SelectMode> = None;

    #[test]
    fn the_first_ctrl_click_selects_the_active_tab_too() {
        let s = clicked(&[(3, CTRL)], &[1, 2, 3, 4], 1);
        assert_eq!(s.ids(), &[1, 3]);
        let s = clicked(&[(3, CTRL), (4, CTRL), (2, CTRL)], &[1, 2, 3, 4], 1);
        assert_eq!(s.ids(), &[1, 3, 4, 2], "in the order picked");
    }

    #[test]
    fn ctrl_click_on_a_selected_tab_takes_it_out_and_one_tab_is_no_selection() {
        let s = clicked(&[(3, CTRL), (4, CTRL), (1, CTRL)], &[1, 2, 3, 4], 1);
        assert_eq!(s.ids(), &[3, 4]);
        let s = clicked(&[(3, CTRL), (3, CTRL)], &[1, 2, 3, 4], 1);
        assert!(s.ids().is_empty());
        // Ctrl+click on the active tab alone selects nothing.
        let s = clicked(&[(1, CTRL)], &[1, 2, 3, 4], 1);
        assert!(s.ids().is_empty());
    }

    #[test]
    fn a_plain_click_ends_the_selection() {
        let s = clicked(&[(3, CTRL), (4, CTRL), (2, PLAIN)], &[1, 2, 3, 4], 1);
        assert!(s.ids().is_empty());
    }

    #[test]
    fn shift_click_selects_the_shown_tabs_from_the_anchor_in_list_order() {
        let shown = [1, 2, 3, 4, 5];
        // From the active tab, downwards and upwards: always in list order.
        assert_eq!(clicked(&[(4, SHIFT)], &shown, 2).ids(), &[2, 3, 4]);
        assert_eq!(clicked(&[(1, SHIFT)], &shown, 3).ids(), &[1, 2, 3]);
        // The anchor is the tab clicked last, and stays for the next range.
        assert_eq!(
            clicked(&[(4, PLAIN), (2, SHIFT)], &shown, 1).ids(),
            &[2, 3, 4]
        );
        assert_eq!(
            clicked(&[(4, PLAIN), (2, SHIFT), (5, SHIFT)], &shown, 1).ids(),
            &[4, 5]
        );
        assert_eq!(
            clicked(&[(2, CTRL), (5, SHIFT)], &shown, 1).ids(),
            &[2, 3, 4, 5],
            "a Ctrl+click moves the anchor"
        );
        // A range of one tab is no selection.
        assert!(clicked(&[(2, SHIFT)], &shown, 2).ids().is_empty());
    }

    #[test]
    fn a_range_skips_tabs_hidden_in_a_collapsed_group_and_spans_pinned_tiles() {
        // 1 and 2 pinned; 3 to 5 in collapsed group 7, where 4 is active; 6 in no group.
        let tabs = [
            (1, None),
            (2, None),
            (3, Some(7)),
            (4, Some(7)),
            (5, Some(7)),
            (6, None),
        ];
        let shown = shown_order(&tabs, |g| g == 7, Some(4));
        assert_eq!(shown, [1, 2, 4, 6]);
        assert_eq!(
            clicked(&[(2, CTRL), (6, SHIFT)], &shown, 4).ids(),
            &[2, 4, 6]
        );
        // Expanded, the group's tabs are in range.
        let shown = shown_order(&tabs, |_| false, Some(4));
        assert_eq!(
            clicked(&[(2, CTRL), (6, SHIFT)], &shown, 4).ids(),
            &[2, 3, 4, 5, 6]
        );
    }

    #[test]
    fn a_range_from_a_hidden_anchor_starts_at_the_active_tab() {
        let shown = [1, 2, 4, 6];
        // Ctrl+click on 3 makes it the anchor; then its group collapses.
        let mut s = Selection::default();
        s.click(3, Toggle, &[1, 2, 3, 4, 6], Some(1));
        s.click(6, Range, &shown, Some(2));
        assert_eq!(s.ids(), &[2, 4, 6]);
    }

    #[test]
    fn clicks_on_tabs_not_shown_change_nothing() {
        let mut s = clicked(&[(3, CTRL)], &[1, 2, 3], 1);
        for mode in [Toggle, Range] {
            s.click(9, mode, &[1, 2, 3], Some(1));
            assert_eq!(s.ids(), &[1, 3]);
        }
    }

    #[test]
    fn showing_a_tab_outside_the_selection_ends_it() {
        let mut s = clicked(&[(3, CTRL)], &[1, 2, 3], 1);
        s.activated(3);
        assert_eq!(s.ids(), &[1, 3], "a selected tab keeps it");
        s.activated(2);
        assert!(s.ids().is_empty());
    }

    #[test]
    fn closed_tabs_leave_the_selection_and_one_left_ends_it() {
        let mut s = clicked(&[(2, CTRL), (3, CTRL)], &[1, 2, 3], 1);
        s.retain(|t| t != 2);
        assert_eq!(s.ids(), &[1, 3]);
        s.retain(|t| t != 3);
        assert!(s.ids().is_empty());
    }

    #[test]
    fn actions_apply_to_the_selection_only_from_a_selected_tab() {
        let s = clicked(&[(3, CTRL)], &[1, 2, 3], 1);
        assert_eq!(s.targets(3), [1, 3]);
        assert_eq!(s.targets(2), [2]);
        assert_eq!(Selection::default().targets(2), [2]);
    }

    /// Drops `stack` before `before` as the shell does: each tab in turn before the
    /// landmark.
    fn drop_stack(order: &[TabId], stack: &[TabId], before: Option<TabId>) -> Vec<TabId> {
        let mut l = list(order, order[0]);
        let landmark = stack_landmark(order, stack, before);
        for &id in stack {
            assert!(l.move_before(id, landmark));
        }
        l.ids().to_vec()
    }

    #[test]
    fn a_dropped_stack_lands_in_its_picked_order() {
        let order = [1, 2, 3, 4, 5, 6];
        assert_eq!(drop_stack(&order, &[5, 2], Some(4)), [1, 3, 5, 2, 4, 6]);
        assert_eq!(drop_stack(&order, &[6, 1, 3], Some(1)), [6, 1, 3, 2, 4, 5]);
        assert_eq!(drop_stack(&order, &[2, 1], None), [3, 4, 5, 6, 2, 1]);
    }

    #[test]
    fn a_stack_dropped_on_its_own_tabs_lands_before_the_next_tab_not_dragged() {
        let order = [1, 2, 3, 4, 5];
        assert_eq!(stack_landmark(&order, &[2, 3], Some(2)), Some(4));
        assert_eq!(drop_stack(&order, &[3, 2], Some(2)), [1, 3, 2, 4, 5]);
        // Its last tabs: the end of the list.
        assert_eq!(stack_landmark(&order, &[4, 5], Some(4)), None);
        assert_eq!(drop_stack(&order, &[5, 4], Some(4)), [1, 2, 3, 5, 4]);
        // A landmark that is not in the order: the end.
        assert_eq!(stack_landmark(&order, &[1], Some(9)), None);
    }

    #[test]
    fn closing_a_selection_shows_the_nearest_tab_that_stays() {
        let order = [1, 2, 3, 4, 5];
        assert_eq!(after_closing(&order, &[2, 3], Some(2)), Some(4));
        assert_eq!(after_closing(&order, &[3, 4, 5], Some(4)), Some(2));
        assert_eq!(
            after_closing(&order, &[2, 3], Some(1)),
            None,
            "the active tab stays"
        );
        assert_eq!(after_closing(&order, &[1, 2, 3, 4, 5], Some(1)), None);
    }
}
