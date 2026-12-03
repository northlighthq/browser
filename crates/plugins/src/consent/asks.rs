//! When a plugin may ask for an optional capability (`docs/plugins/permissions.md`,
//! section 5): only one its manifest lists as optional and it does not hold, only
//! during a gesture of the user's that no other ask used, and at most
//! [`MAX_ASKS_PER_DAY`] times a day per capability. An ask the user dismisses or leaves
//! unanswered is a denial.

use ipc::request::ErrorCode;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

/// Most asks per plugin and capability in [`DAY`].
pub const MAX_ASKS_PER_DAY: usize = 3;
/// The window [`MAX_ASKS_PER_DAY`] counts over.
pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Why an ask was refused without asking the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The manifest does not list it as optional (a required one was accepted with the
    /// install; an unlisted one is never granted).
    NotOptional,
    AlreadyGranted,
    /// No gesture, or one an ask already used.
    NoGesture,
    TooOften,
}

impl Refusal {
    /// The protocol's error for it: 403 for what the plugin may never ask, 409 for what
    /// it holds already, 400 for an ask without a fresh gesture, 429 for too many asks.
    pub fn code(&self) -> ErrorCode {
        match self {
            Refusal::NotOptional => ErrorCode::Denied,
            Refusal::AlreadyGranted => ErrorCode::Conflict,
            Refusal::NoGesture => ErrorCode::Invalid,
            Refusal::TooOften => ErrorCode::RateLimited,
        }
    }
}

/// The asks of every plugin in this session.
#[derive(Debug, Default)]
pub struct Asks {
    times: BTreeMap<(String, String), VecDeque<Instant>>,
    /// Gestures an ask has used, per plugin.
    used: BTreeMap<String, BTreeSet<u64>>,
}

impl Asks {
    /// Decides whether `plugin` may ask the user for `capability` now, during the
    /// gesture `gesture` (the browser's token of a gesture on the plugin's control;
    /// `None` without one). On success the ask is counted and the gesture used.
    pub fn may_ask(
        &mut self,
        plugin: &str,
        capability: &str,
        optional: bool,
        granted: bool,
        gesture: Option<u64>,
        now: Instant,
    ) -> Result<(), Refusal> {
        if !optional {
            return Err(Refusal::NotOptional);
        }
        if granted {
            return Err(Refusal::AlreadyGranted);
        }
        let Some(gesture) = gesture else {
            return Err(Refusal::NoGesture);
        };
        if self
            .used
            .get(plugin)
            .is_some_and(|used| used.contains(&gesture))
        {
            return Err(Refusal::NoGesture);
        }
        let times = self
            .times
            .entry((plugin.to_string(), capability.to_string()))
            .or_default();
        while times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= DAY)
        {
            times.pop_front();
        }
        if times.len() >= MAX_ASKS_PER_DAY {
            return Err(Refusal::TooOften);
        }
        times.push_back(now);
        self.used
            .entry(plugin.to_string())
            .or_default()
            .insert(gesture);
        Ok(())
    }

    /// Forgets a plugin (uninstalled).
    pub fn forget(&mut self, plugin: &str) {
        self.times.retain(|(p, _), _| p != plugin);
        self.used.remove(plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_optional_ungranted_capabilities_are_asked() {
        let now = Instant::now();
        let mut asks = Asks::default();
        assert_eq!(
            asks.may_ask("a", "tabs.read", false, false, Some(1), now),
            Err(Refusal::NotOptional)
        );
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, true, Some(1), now),
            Err(Refusal::AlreadyGranted)
        );
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(1), now),
            Ok(())
        );
    }

    #[test]
    fn an_ask_needs_a_gesture_that_no_other_ask_used() {
        let now = Instant::now();
        let mut asks = Asks::default();
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, None, now),
            Err(Refusal::NoGesture)
        );
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(7), now),
            Ok(())
        );
        // Denied, asked again in the same gesture, or for another capability in it.
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(7), now),
            Err(Refusal::NoGesture)
        );
        assert_eq!(
            asks.may_ask("a", "tabs.urls", true, false, Some(7), now),
            Err(Refusal::NoGesture)
        );
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(8), now),
            Ok(())
        );
    }

    #[test]
    fn at_most_three_asks_a_day_per_capability() {
        let start = Instant::now();
        let mut asks = Asks::default();
        for gesture in 0..3 {
            let now = start + Duration::from_secs(gesture * 60);
            assert_eq!(
                asks.may_ask("a", "tabs.read", true, false, Some(gesture), now),
                Ok(())
            );
        }
        let later = start + Duration::from_secs(3_600);
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(10), later),
            Err(Refusal::TooOften)
        );
        // Another capability and another plugin count on their own.
        assert_eq!(
            asks.may_ask("a", "tabs.urls", true, false, Some(11), later),
            Ok(())
        );
        assert_eq!(
            asks.may_ask("b", "tabs.read", true, false, Some(10), later),
            Ok(())
        );
        // A day after the first ask, one more is allowed.
        let next_day = start + DAY;
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(12), next_day),
            Ok(())
        );
        assert_eq!(
            asks.may_ask("a", "tabs.read", true, false, Some(13), next_day),
            Err(Refusal::TooOften)
        );
    }

    #[test]
    fn statuses_tell_the_plugin_why() {
        assert_eq!(Refusal::NotOptional.code(), ErrorCode::Denied);
        assert_eq!(Refusal::TooOften.code(), ErrorCode::RateLimited);
    }
}
