//! Decides which background tabs to freeze or discard.
//!
//! Two levers, applied to tabs the user is not looking at:
//! - **Freeze** (Page Lifecycle "frozen"): the page keeps its state but runs no tasks,
//!   so it costs no CPU. Its memory stays resident.
//! - **Discard**: the tab's browser is destroyed and the tab is reloaded when the user
//!   returns. This is the only lever that returns memory, so it is used when the
//!   browser's measured memory exceeds the budget, least recently used tab first.
//!
//! A frozen page keeps holding Web Locks and IndexedDB locks, which can stall another
//! tab of the same origin that waits for them. Without a signal for held locks, tabs
//! whose origin is open in more than one tab are never frozen; discarding is safe
//! because it releases the locks.

use crate::tabs::TabId;
use std::time::Duration;

/// What the governor knows about a tab at decision time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabFacts {
    pub id: TabId,
    pub active: bool,
    pub frozen: bool,
    pub discarded: bool,
    pub audible: bool,
    pub loading: bool,
    /// The user typed into the page since it last navigated; discarding would lose it.
    pub user_input: bool,
    /// Number of open tabs (including this one) showing the same origin.
    pub same_origin_tabs: usize,
    /// How long the tab has been in the background (zero for the active tab).
    pub background_for: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Freeze(TabId),
    Discard(TabId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Background time after which a tab is frozen.
    pub freeze_after: Duration,
    /// Memory budget for all browser processes, in bytes.
    pub budget_bytes: u64,
    /// Background time a tab must have before it may be discarded, so a tab the user
    /// just left is not thrown away immediately.
    pub min_background_before_discard: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            freeze_after: Duration::from_secs(30),
            budget_bytes: 1024 * 1024 * 1024,
            min_background_before_discard: Duration::from_secs(10),
        }
    }
}

/// Returns the actions to take now. At most one discard is returned per call, so the
/// caller can re-measure before discarding more.
pub fn decide(policy: &Policy, tabs: &[TabFacts], used_bytes: Option<u64>) -> Vec<Action> {
    let mut actions: Vec<Action> = tabs
        .iter()
        .filter(|t| can_freeze(policy, t))
        .map(|t| Action::Freeze(t.id))
        .collect();

    if used_bytes.is_some_and(|used| used > policy.budget_bytes)
        && let Some(victim) = tabs
            .iter()
            .filter(|t| can_discard(policy, t))
            .max_by_key(|t| t.background_for)
    {
        actions.retain(|a| *a != Action::Freeze(victim.id));
        actions.push(Action::Discard(victim.id));
    }
    actions
}

/// The origin (`scheme://host[:port]`) of an http(s) URL, used to group tabs.
pub fn origin(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if host_end == 0 {
        return None;
    }
    Some(&url[..scheme.len() + 3 + host_end])
}

fn sleeping_allowed(t: &TabFacts) -> bool {
    !t.active && !t.discarded && !t.audible && !t.loading
}

fn can_freeze(policy: &Policy, t: &TabFacts) -> bool {
    sleeping_allowed(t)
        && !t.frozen
        && t.same_origin_tabs <= 1
        && t.background_for >= policy.freeze_after
}

fn can_discard(policy: &Policy, t: &TabFacts) -> bool {
    sleeping_allowed(t) && !t.user_input && t.background_for >= policy.min_background_before_discard
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn tab(id: TabId, background_secs: u64) -> TabFacts {
        TabFacts {
            id,
            active: false,
            frozen: false,
            discarded: false,
            audible: false,
            loading: false,
            user_input: false,
            same_origin_tabs: 1,
            background_for: Duration::from_secs(background_secs),
        }
    }

    fn active(id: TabId) -> TabFacts {
        TabFacts {
            active: true,
            ..tab(id, 0)
        }
    }

    #[test]
    fn freezes_tabs_in_background_long_enough() {
        let p = Policy::default();
        let actions = decide(&p, &[active(1), tab(2, 31), tab(3, 5)], Some(0));
        assert_eq!(actions, vec![Action::Freeze(2)]);
    }

    #[test]
    fn never_freezes_protected_tabs() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                audible: true,
                ..tab(2, 99)
            },
            TabFacts {
                loading: true,
                ..tab(3, 99)
            },
            TabFacts {
                frozen: true,
                ..tab(4, 99)
            },
            TabFacts {
                discarded: true,
                ..tab(5, 99)
            },
            TabFacts {
                same_origin_tabs: 2,
                ..tab(6, 99)
            },
        ];
        assert_eq!(decide(&p, &tabs, Some(0)), vec![]);
    }

    #[test]
    fn typed_input_does_not_prevent_freezing() {
        let p = Policy::default();
        let tabs = [TabFacts {
            user_input: true,
            ..tab(2, 99)
        }];
        assert_eq!(decide(&p, &tabs, Some(0)), vec![Action::Freeze(2)]);
    }

    #[test]
    fn discards_least_recently_used_tab_over_budget() {
        let p = Policy::default();
        let tabs = [active(1), tab(2, 300), tab(3, 900), tab(4, 60)];
        let actions = decide(&p, &tabs, Some(2 * GIB));
        assert!(actions.contains(&Action::Discard(3)), "{actions:?}");
        assert!(!actions.contains(&Action::Freeze(3)), "{actions:?}");
        assert_eq!(
            actions
                .iter()
                .filter(|a| matches!(a, Action::Discard(_)))
                .count(),
            1
        );
    }

    #[test]
    fn no_discard_within_budget_or_without_measurement() {
        let p = Policy::default();
        let tabs = [active(1), tab(2, 900)];
        assert!(
            !decide(&p, &tabs, Some(GIB / 2))
                .iter()
                .any(|a| matches!(a, Action::Discard(_)))
        );
        assert!(
            !decide(&p, &tabs, None)
                .iter()
                .any(|a| matches!(a, Action::Discard(_)))
        );
    }

    #[test]
    fn discard_skips_tabs_with_user_input_or_just_left() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                user_input: true,
                ..tab(2, 900)
            },
            tab(3, 3),
        ];
        assert!(
            !decide(&p, &tabs, Some(2 * GIB))
                .iter()
                .any(|a| matches!(a, Action::Discard(_)))
        );
    }

    #[test]
    fn multi_tab_origins_are_discarded_not_frozen() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                same_origin_tabs: 3,
                ..tab(2, 900)
            },
        ];
        assert_eq!(decide(&p, &tabs, Some(2 * GIB)), vec![Action::Discard(2)]);
    }

    #[test]
    fn origin_of_http_urls() {
        assert_eq!(
            origin("https://mail.example.com/u/0/#inbox"),
            Some("https://mail.example.com")
        );
        assert_eq!(
            origin("http://localhost:8080?x=1"),
            Some("http://localhost:8080")
        );
        assert_eq!(origin("https://a.test"), Some("https://a.test"));
        assert_eq!(origin("about:blank"), None);
        assert_eq!(origin("data:text/html,x"), None);
        assert_eq!(origin("file:///tmp/a.html"), None);
        assert_eq!(origin("https:///path"), None);
    }

    #[test]
    fn frozen_tabs_can_still_be_discarded() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                frozen: true,
                ..tab(2, 900)
            },
        ];
        assert_eq!(decide(&p, &tabs, Some(2 * GIB)), vec![Action::Discard(2)]);
    }
}
