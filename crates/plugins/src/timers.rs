//! A plugin's timers (`timer_set`, `timer_clear`; `docs/plugins/host-api.md`,
//! section 3.1), kept by the browser.
//!
//! Timers belong to the plugin, not to its instance: an instance is unloaded after 30 s
//! without activity, and a timer that fires while it is unloaded wakes it. The shortest
//! interval depends on whether one of the plugin's widgets is visible: 1 s while one
//! is, 60 s otherwise (or during an agent session, once there are any). The minimum is
//! checked when a timer is set and again each time it fires, so a timer set at 1 s
//! while a widget was visible fires at most once a minute after the widget is hidden.

use ipc::names::Key;
use ipc::request::{Error, ErrorCode};
use ipc::text::Text;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Timers one plugin may have (host-api, section 3.1).
pub const MAX_TIMERS: usize = 16;
/// The shortest timer while one of the plugin's widgets is visible.
pub const MIN_VISIBLE: Duration = Duration::from_secs(1);
/// The shortest timer otherwise.
pub const MIN_HIDDEN: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Timer {
    due: Instant,
    every: Option<Duration>,
}

/// One plugin's timers.
#[derive(Debug, Clone, Default)]
pub struct Timers {
    timers: BTreeMap<String, Timer>,
}

/// The shortest timer a plugin may set now.
pub fn minimum(visible: bool) -> Duration {
    if visible { MIN_VISIBLE } else { MIN_HIDDEN }
}

impl Timers {
    /// `timer_set`: sets or replaces the timer `name`. 400 when a time is under the
    /// minimum, 507 when it would be the 17th timer.
    pub fn set(
        &mut self,
        name: &Key,
        after: Duration,
        every: Option<Duration>,
        visible: bool,
        now: Instant,
    ) -> Result<(), Error> {
        let min = minimum(visible);
        if after < min || every.is_some_and(|e| e < min) {
            let detail = if visible {
                "timers are at least 1 s"
            } else {
                "timers are at least 60 s while none of the plugin's widgets is visible"
            };
            return Err(Error {
                code: ErrorCode::Invalid,
                detail: Text::truncated(detail),
            });
        }
        if !self.timers.contains_key(name.as_str()) && self.timers.len() >= MAX_TIMERS {
            return Err(Error {
                code: ErrorCode::Quota,
                detail: Text::truncated("a plugin has at most 16 timers"),
            });
        }
        self.timers.insert(
            name.as_str().to_string(),
            Timer {
                due: now + after,
                every,
            },
        );
        Ok(())
    }

    /// `timer_clear`: done whether or not the timer existed.
    pub fn clear(&mut self, name: &Key) {
        self.timers.remove(name.as_str());
    }

    pub fn clear_all(&mut self) {
        self.timers.clear();
    }

    /// The earliest due time.
    pub fn next_due(&self) -> Option<Instant> {
        self.timers.values().map(|t| t.due).min()
    }

    /// The timers due at `now`, by name. One-shot timers are removed; repeating ones are
    /// due again after their interval, held to the minimum for `visible` at `now`. A
    /// repeating timer that fell behind (the browser was busy or suspended) fires once
    /// and is due one interval from now, not once per missed interval.
    pub fn fire(&mut self, visible: bool, now: Instant) -> Vec<String> {
        let min = minimum(visible);
        let mut fired = Vec::new();
        self.timers.retain(|name, timer| {
            if timer.due > now {
                return true;
            }
            fired.push(name.clone());
            match timer.every {
                Some(every) => {
                    timer.due = now + every.max(min);
                    true
                }
                None => false,
            }
        });
        fired
    }

    pub fn len(&self) -> usize {
        self.timers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.timers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Key {
        Key::new(s).unwrap()
    }

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn the_minimum_is_one_second_while_visible_and_a_minute_otherwise() {
        let now = Instant::now();
        let mut timers = Timers::default();
        assert!(timers.set(&key("a"), S, Some(S), true, now).is_ok());
        let refused = timers.set(&key("b"), S, None, false, now).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Invalid);
        assert!(refused.detail.contains("60 s"));
        let refused = timers
            .set(&key("b"), 60 * S, Some(59 * S), false, now)
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::Invalid);
        assert!(
            timers
                .set(&key("b"), 60 * S, Some(60 * S), false, now)
                .is_ok()
        );
        let under = Duration::from_millis(999);
        assert!(timers.set(&key("c"), under, None, true, now).is_err());
    }

    #[test]
    fn a_fast_timer_slows_to_a_minute_once_no_widget_is_visible() {
        let start = Instant::now();
        let mut timers = Timers::default();
        timers.set(&key("tick"), S, Some(S), true, start).unwrap();
        assert_eq!(timers.fire(true, start + S), ["tick"]);
        assert_eq!(timers.next_due(), Some(start + 2 * S));
        // Hidden now: it fires once more, then a minute later.
        assert_eq!(timers.fire(false, start + 2 * S), ["tick"]);
        assert_eq!(timers.next_due(), Some(start + 62 * S));
        assert!(timers.fire(false, start + 61 * S).is_empty());
        assert_eq!(timers.fire(true, start + 62 * S), ["tick"]);
        assert_eq!(timers.next_due(), Some(start + 63 * S));
    }

    #[test]
    fn one_shot_timers_fire_once_and_repeating_ones_do_not_catch_up() {
        let start = Instant::now();
        let mut timers = Timers::default();
        timers
            .set(&key("once"), 60 * S, None, false, start)
            .unwrap();
        timers
            .set(&key("again"), 60 * S, Some(60 * S), false, start)
            .unwrap();
        assert!(timers.fire(false, start + 59 * S).is_empty());
        let late = start + 600 * S;
        assert_eq!(timers.fire(false, late), ["again", "once"]);
        assert_eq!(timers.len(), 1);
        assert_eq!(timers.next_due(), Some(late + 60 * S));
    }

    #[test]
    fn setting_a_name_again_replaces_it_and_sixteen_is_the_limit() {
        let now = Instant::now();
        let mut timers = Timers::default();
        for i in 0..MAX_TIMERS {
            timers
                .set(&key(&format!("t{i}")), 60 * S, None, false, now)
                .unwrap();
        }
        let refused = timers
            .set(&key("one-more"), 60 * S, None, false, now)
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::Quota);
        // The same name replaces its timer: still 16.
        timers.set(&key("t0"), 120 * S, None, false, now).unwrap();
        assert_eq!(timers.len(), MAX_TIMERS);
        timers.clear(&key("t1"));
        timers.clear(&key("never-set"));
        assert_eq!(timers.len(), MAX_TIMERS - 1);
        assert!(
            timers
                .set(&key("one-more"), 60 * S, None, false, now)
                .is_ok()
        );
        // t0 is due at its new time.
        let fired = timers.fire(false, now + 60 * S);
        assert!(!fired.contains(&"t0".to_string()));
        assert!(
            timers
                .fire(false, now + 120 * S)
                .contains(&"t0".to_string())
        );
    }
}
