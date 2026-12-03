//! Audit counts (`docs/plugins/permissions.md`, section 7): per plugin and capability,
//! how many items of High and Critical data the plugin received, in the last hour and
//! in the session, kept in memory only. The counts never contain the data.
//!
//! A plugin whose reads of High-grade data exceed [`ALERT_READS`] within [`ALERT_WINDOW`]
//! is reported once per window, so the user hears of a plugin that reads far more than
//! its purpose needs.

use crate::capabilities::{Capability, Grade};
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// Reads within [`ALERT_WINDOW`] above which a plugin is reported.
pub const ALERT_READS: u64 = 1_000;
pub const ALERT_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The recent period the settings show.
pub const RECENT: Duration = Duration::from_secs(60 * 60);
/// Counts are kept per minute.
const BUCKET: Duration = Duration::from_secs(60);

/// Reads of one capability by one plugin.
#[derive(Debug, Default)]
struct Counter {
    /// Per-minute buckets of the last [`RECENT`]: start and count, oldest first.
    buckets: VecDeque<(Instant, u64)>,
    session: u64,
    /// When the plugin was last reported, so it is reported once per window.
    reported: Option<Instant>,
}

impl Counter {
    fn prune(&mut self, now: Instant) {
        while self
            .buckets
            .front()
            .is_some_and(|(start, _)| now.saturating_duration_since(*start) >= RECENT)
        {
            self.buckets.pop_front();
        }
    }

    fn within(&self, now: Instant, window: Duration) -> u64 {
        self.buckets
            .iter()
            .filter(|(start, _)| now.saturating_duration_since(*start) < window)
            .map(|(_, n)| n)
            .sum()
    }
}

/// One line of a plugin's audit counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct AuditCount {
    pub capability: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub last_hour: u64,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub session: u64,
}

/// A plugin that read more than [`ALERT_READS`] items within [`ALERT_WINDOW`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub plugin: String,
    pub capability: Capability,
    pub reads: u64,
}

/// The audit counts of the session.
#[derive(Debug, Default)]
pub struct Audit {
    counters: BTreeMap<(String, Capability), Counter>,
}

impl Audit {
    /// Whether reads of `capability` are counted: High and Critical data.
    pub fn counts(capability: Capability) -> bool {
        matches!(capability.grade(), Grade::High | Grade::Critical)
    }

    /// Records that `plugin` received `items` items of data `capability` guards. Returns
    /// an alert the first time in a window that its High-grade reads exceed the limit.
    pub fn record(
        &mut self,
        plugin: &str,
        capability: Capability,
        items: u64,
        now: Instant,
    ) -> Option<Alert> {
        if !Audit::counts(capability) || items == 0 {
            return None;
        }
        let counter = self
            .counters
            .entry((plugin.to_string(), capability))
            .or_default();
        counter.prune(now);
        match counter.buckets.back_mut() {
            Some((start, n)) if now.saturating_duration_since(*start) < BUCKET => *n += items,
            _ => counter.buckets.push_back((now, items)),
        }
        counter.session = counter.session.saturating_add(items);
        if capability.grade() != Grade::High {
            return None;
        }
        let reads = counter.within(now, ALERT_WINDOW);
        let quiet = counter
            .reported
            .is_none_or(|at| now.saturating_duration_since(at) >= ALERT_WINDOW);
        if reads > ALERT_READS && quiet {
            counter.reported = Some(now);
            Some(Alert {
                plugin: plugin.to_string(),
                capability,
                reads,
            })
        } else {
            None
        }
    }

    /// `plugin`'s counts, by capability name.
    pub fn of(&mut self, plugin: &str, now: Instant) -> Vec<AuditCount> {
        self.counters
            .iter_mut()
            .filter(|((p, _), _)| p == plugin)
            .map(|((_, capability), counter)| {
                counter.prune(now);
                AuditCount {
                    capability: capability.name().to_string(),
                    last_hour: counter.within(now, RECENT),
                    session: counter.session,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, s: u64) -> Instant {
        start + Duration::from_secs(s)
    }

    #[test]
    fn only_high_and_critical_reads_are_counted() {
        let t = Instant::now();
        let mut audit = Audit::default();
        for capability in Capability::ALL {
            audit.record("a", capability, 2, t);
        }
        let counted: Vec<String> = audit.of("a", t).into_iter().map(|c| c.capability).collect();
        let expected: Vec<String> = Capability::ALL
            .into_iter()
            .filter(|c| matches!(c.grade(), Grade::High | Grade::Critical))
            .map(|c| c.name().to_string())
            .collect();
        let mut counted = counted;
        counted.sort();
        let mut expected = expected;
        expected.sort();
        assert_eq!(counted, expected);
    }

    #[test]
    fn counts_cover_the_last_hour_and_the_session() {
        let t = Instant::now();
        let mut audit = Audit::default();
        audit.record("a", Capability::TabsUrls, 100, t);
        audit.record("a", Capability::TabsUrls, 42, at(t, 30 * 60));
        audit.record("b", Capability::TabsUrls, 7, t);
        let counts = audit.of("a", at(t, 61 * 60));
        assert_eq!(
            counts,
            [AuditCount {
                capability: "tabs.urls".to_string(),
                last_hour: 42,
                session: 142
            }]
        );
    }

    #[test]
    fn a_plugin_reading_too_much_is_reported_once_per_window() {
        let t = Instant::now();
        let mut audit = Audit::default();
        assert_eq!(audit.record("a", Capability::TabsUrls, 1_000, t), None);
        let alert = audit
            .record("a", Capability::TabsUrls, 1, at(t, 60))
            .unwrap();
        assert_eq!(alert.reads, 1_001);
        assert_eq!(
            audit.record("a", Capability::TabsUrls, 500, at(t, 120)),
            None
        );
        // Reads spread over more than the window do not add up to an alert.
        let mut slow = Audit::default();
        for minute in 0..20 {
            assert_eq!(
                slow.record("a", Capability::TabsUrls, 99, at(t, minute * 60)),
                None
            );
        }
        // Critical reads are counted but do not raise the High-grade alert.
        let mut critical = Audit::default();
        assert_eq!(critical.record("a", Capability::PageRead, 5_000, t), None);
    }
}
