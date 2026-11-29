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

    /// Activates the next (`step = 1`) or previous (`step = -1`) tab, wrapping around.
    pub fn cycle(&mut self, step: isize) -> Option<TabId> {
        let len = self.order.len() as isize;
        let current = self
            .active
            .and_then(|a| self.order.iter().position(|&t| t == a))?;
        let next = (current as isize + step).rem_euclid(len) as usize;
        self.active = Some(self.order[next]);
        self.active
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
    fn cycling_wraps_both_ways() {
        let mut l = list(&[1, 2, 3], 3);
        assert_eq!(l.cycle(1), Some(1));
        assert_eq!(l.cycle(-1), Some(3));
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
    fn pinned_tabs_must_lead_the_list() {
        assert!(pinned_first(&[]));
        assert!(pinned_first(&[true, true, false, false]));
        assert!(pinned_first(&[false, false]));
        assert!(pinned_first(&[true]));
        assert!(!pinned_first(&[false, true]));
        assert!(!pinned_first(&[true, false, true]));
    }

    #[test]
    fn cycling_empty_list_does_nothing() {
        assert_eq!(TabList::default().cycle(1), None);
    }
}
