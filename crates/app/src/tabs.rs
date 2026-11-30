//! Tab order and selection, independent of CEF.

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
