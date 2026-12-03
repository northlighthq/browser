//! Decides which background tabs to freeze or discard.
//!
//! Three levers, applied to tabs the user is not looking at:
//! - **Freeze** (Page Lifecycle "frozen"): the page keeps its state but runs no tasks,
//!   so it costs no CPU. Its memory stays resident.
//! - **Compress**: a frozen tab's renderers are compressed into zram, and when the
//!   browser exceeds its memory budget, cold memory of other background tabs too. Pages
//!   keep their state and cost a fraction of their size; touching them again
//!   decompresses them. Nothing is compressed before Chromium's background purge (a
//!   full garbage collection in every hidden renderer) can have finished, because the
//!   collection reads the whole heap back (`COMPRESS_AFTER`).
//! - **Discard**: the tab's browser is destroyed and the tab is reloaded when the user
//!   returns. Used over budget when compressing is unavailable or no longer helps,
//!   least recently used tab first, and only for tabs left unused for most of a day
//!   while very many tabs are open: a reload loses what the page held, so freezing and
//!   compressing carry the load until then. Pinned tabs are never discarded.
//!   When the whole system runs out of memory and swap, the least recently used tabs are
//!   discarded whatever their age and the tab count: the kernel's out-of-memory killer
//!   would otherwise kill renderers, and a crashed tab loses more than a reloaded one.
//!
//! A tab the user marked "keep active" is left alone by all three.
//!
//! A frozen page keeps holding Web Locks and IndexedDB locks, which can stall another
//! tab of the same origin that waits for them. A tab whose origin is open in more than
//! one tab is therefore frozen only right after its page reported holding none
//! (`Action::Probe`, see `locks`); a page that holds one is asked again only after
//! `Policy::probe_retry`. Between the answer and the freeze (one governor tick) the
//! page can still take a lock; that window is accepted. Discarding is safe because it
//! releases the locks.

use crate::workspace::tabs::TabId;
use std::collections::HashSet;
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
    /// Pinned by the user: never discarded.
    pub pinned: bool,
    /// Marked "keep active" by the user: never frozen, compressed or discarded.
    pub keep_active: bool,
    /// Number of open tabs (including this one) showing the same origin.
    pub same_origin_tabs: usize,
    /// Time since the page was last asked whether it holds locks (`Action::Probe`),
    /// `None` if never since it was loaded.
    pub since_probe: Option<Duration>,
    /// The page answered that last question: it holds no Web Lock and no IndexedDB
    /// database. `false` while the answer is pending, and when it never came.
    pub probe_free: bool,
    /// How long the tab has been in the background (zero for the active tab).
    pub background_for: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Freeze(TabId),
    /// Compress this many bytes of cold memory.
    Compress(u64),
    Discard(TabId),
    /// Ask the page whether it holds locks other tabs of its site may wait for (see
    /// `locks`).
    Probe(TabId),
}

/// Latest time after a tab was hidden at which Chromium's background purge starts: the
/// `memory_purge_background_max_delay` the browser sets in `tuning::ENABLED_FEATURES`.
pub const BACKGROUND_PURGE_MAX_DELAY: Duration = Duration::from_secs(20);

/// Time for the full garbage collection that the purge starts (a critical
/// memory-pressure signal; V8 and Oilpan mark the whole heap). In the diagnostics of
/// `results/frozen-touch-2026-12-01` (purge 10-20 s and 15-20 s after hiding, sampled
/// every 5 s), every renderer's collection had ended 10 s after the latest purge time;
/// 15 s leaves one more sample of slack for a loaded machine.
const PURGE_GC_MARGIN: Duration = Duration::from_secs(15);

/// Background time before a tab's renderers may be compressed. Compressed earlier, the
/// purge's collection reads the memory back from zram: 70 % of it within 150 s in the
/// diagnostics above.
pub const COMPRESS_AFTER: Duration = BACKGROUND_PURGE_MAX_DELAY.saturating_add(PURGE_GC_MARGIN);

/// Extra memory requested from compression beyond the overshoot, so the next sample
/// lands below the budget instead of on it.
const COMPRESS_MARGIN: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Background time after which a tab is frozen.
    pub freeze_after: Duration,
    /// Memory budget for all browser processes, in bytes.
    pub budget_bytes: u64,
    /// Background time a tab must have before it may be discarded, so a tab the user
    /// just left is not thrown away immediately.
    pub min_background_before_discard: Duration,
    /// Minimum time between two discards, so the memory freed by one discard shows up in
    /// the measurement before the next is decided.
    pub discard_cooldown: Duration,
    /// Time a tab must have gone unused (in the background) before it may be discarded.
    pub discard_unused_for: Duration,
    /// Open tabs (discarded ones included) below which no tab is discarded.
    pub discard_min_tabs: usize,
    /// How long a page's answer that it holds no lock allows freezing it.
    pub probe_fresh: Duration,
    /// Time before a page that held a lock (or did not answer) is asked again.
    pub probe_retry: Duration,
}

/// Default for `Policy::discard_unused_for`: a tab left alone since the previous working
/// day. Researchers keep pages open as notes for days; a reload loses their scroll
/// position, history and typed text, so only tabs this cold are worth that cost.
pub const DISCARD_UNUSED_FOR: Duration = Duration::from_secs(12 * 60 * 60);

/// Default for `Policy::discard_min_tabs`. With fewer tabs, frozen and compressed tabs
/// fit in the memory of the machines the browser targets (8 GB) without reloads.
pub const DISCARD_MIN_TABS: usize = 100;

impl Default for Policy {
    fn default() -> Self {
        Self {
            freeze_after: Duration::from_secs(30),
            budget_bytes: 1024 * 1024 * 1024,
            min_background_before_discard: Duration::from_secs(10),
            discard_cooldown: Duration::from_secs(4),
            discard_unused_for: DISCARD_UNUSED_FOR,
            discard_min_tabs: DISCARD_MIN_TABS,
            // Two governor ticks: the answer is used by the next decision.
            probe_fresh: Duration::from_secs(5),
            // Asking runs a little script in the page, which wakes it and reads some of
            // its compressed memory back.
            probe_retry: Duration::from_secs(10 * 60),
        }
    }
}

/// Frozen tabs whose renderers to compress now: frozen tabs that may be compressed (see
/// `compressible`) and are not in `done` (tabs compressed since they were last frozen).
/// A frozen page runs no tasks, so once Chromium's background purge is over its memory
/// stays cold until the user returns; compressing it then keeps the memory for live
/// pages instead of waiting until the browser is over its budget.
pub fn compress_after_freeze(
    policy: &Policy,
    tabs: &[TabFacts],
    done: &HashSet<TabId>,
) -> Vec<TabId> {
    tabs.iter()
        .filter(|t| t.frozen && compressible(policy, t) && !done.contains(&t.id))
        .map(|t| t.id)
        .collect()
}

/// Returns the actions to take now. Over budget (or under system `pressure`, see
/// below), compression is preferred when
/// `can_compress` (zram available, frozen tabs present, the last compression helped
/// and its cooldown passed); otherwise at most one discard is returned per call, none
/// until `discard_cooldown` has passed since the last one (`since_last_discard`), and
/// none while fewer than `discard_min_tabs` tabs are open (`tabs` holds every tab).
///
/// Under system `pressure` (the machine runs out of memory whatever the budget) the
/// governor acts as if over budget, and may discard any tab left for
/// `min_background_before_discard` whatever its unused time and the tab count: the
/// kernel's out-of-memory killer would otherwise kill renderers, and a crashed tab loses
/// more than a discarded one. Pinned tabs, tabs kept active and tabs with typed input
/// stay protected.
pub fn decide(
    policy: &Policy,
    tabs: &[TabFacts],
    used_bytes: Option<u64>,
    since_last_discard: Option<Duration>,
    can_compress: bool,
    pressure: bool,
) -> Vec<Action> {
    // Act at 95 % of the budget: measurements lag the effect of compressing and
    // discarding, so acting only above the budget lets samples land over it.
    let threshold = policy.budget_bytes / 20 * 19;
    let over_budget = used_bytes.map_or(0, |used| used.saturating_sub(threshold));
    let over = if pressure {
        over_budget.max(COMPRESS_MARGIN)
    } else {
        over_budget
    };
    // Over budget, background tabs are frozen sooner so that their memory becomes cold
    // and can be compressed instead of being discarded.
    let freeze_after = if over > 0 {
        policy.min_background_before_discard
    } else {
        policy.freeze_after
    };
    let mut actions: Vec<Action> = tabs
        .iter()
        .filter(|t| can_freeze(policy, t, freeze_after))
        .map(|t| Action::Freeze(t.id))
        .collect();
    actions.extend(
        tabs.iter()
            .filter(|t| needs_probe(policy, t, freeze_after))
            .map(|t| Action::Probe(t.id)),
    );

    if over > 0 && can_compress {
        actions.push(Action::Compress(over + COMPRESS_MARGIN));
        return actions;
    }

    let cooled_down = since_last_discard.is_none_or(|d| d >= policy.discard_cooldown);
    if cooled_down
        && over > 0
        && (pressure || tabs.len() >= policy.discard_min_tabs)
        && let Some(victim) = tabs
            .iter()
            .filter(|t| can_discard(policy, t, pressure))
            .max_by_key(|t| t.background_for)
    {
        actions.retain(|a| *a != Action::Freeze(victim.id) && *a != Action::Probe(victim.id));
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

/// Whether a tab's memory may be compressed: a live background tab that is not loading
/// or playing audio and has been in the background for `COMPRESS_AFTER`, so Chromium's
/// background purge is over (over budget too: the tab can be frozen or discarded
/// sooner, not compressed). Compressing keeps the page's state, typed input included,
/// and holds no locks, so unlike freezing it is allowed for tabs of multi-tab origins.
/// A tab that is not compressible keeps the renderers it shares with other tabs
/// uncompressed (see `compressible_renderers`); a renderer becomes hidden, and starts
/// its purge timer, only when its last tab is hidden.
pub fn compressible(policy: &Policy, t: &TabFacts) -> bool {
    sleeping_allowed(t)
        && t.background_for >= COMPRESS_AFTER.max(policy.min_background_before_discard)
}

/// Renderers (by client id) that host only compressible tabs. Each entry pairs whether
/// a tab may be compressed with the renderers of its frames; a renderer that also hosts
/// a tab in use (or the browser UI) is left out.
pub fn compressible_renderers(tabs: &[(bool, Vec<u32>)]) -> HashSet<u32> {
    let mut cold = HashSet::new();
    let mut in_use = HashSet::new();
    for (compressible, renderers) in tabs {
        let set = if *compressible {
            &mut cold
        } else {
            &mut in_use
        };
        set.extend(renderers.iter().copied());
    }
    cold.retain(|id| !in_use.contains(id));
    cold
}

/// The renderer client id at the start of a CEF frame identifier
/// (`<client id in hex>-<token>`, `libcef/common/frame_util.cc`).
pub fn frame_client_id(frame_id: &str) -> Option<u32> {
    let (hex, token) = frame_id.split_once('-')?;
    if token.is_empty() {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn sleeping_allowed(t: &TabFacts) -> bool {
    !t.active && !t.discarded && !t.audible && !t.loading && !t.keep_active
}

fn can_freeze(policy: &Policy, t: &TabFacts, freeze_after: Duration) -> bool {
    sleeping_allowed(t)
        && !t.frozen
        && t.background_for >= freeze_after
        && (t.same_origin_tabs <= 1 || answered_free(policy, t))
}

/// The page answered, moments ago, that it holds no lock.
fn answered_free(policy: &Policy, t: &TabFacts) -> bool {
    t.probe_free && t.since_probe.is_some_and(|d| d <= policy.probe_fresh)
}

/// A tab that would be frozen if its origin were not open in other tabs, and that may
/// be asked about its locks now: never asked, its "no lock" answer too old to use, or
/// its last "busy" (or missing) answer older than `probe_retry`.
fn needs_probe(policy: &Policy, t: &TabFacts, freeze_after: Duration) -> bool {
    let due = match t.since_probe {
        None => true,
        Some(d) if t.probe_free => d > policy.probe_fresh,
        Some(d) => d >= policy.probe_retry,
    };
    sleeping_allowed(t)
        && !t.frozen
        && t.background_for >= freeze_after
        && t.same_origin_tabs > 1
        && due
}

fn can_discard(policy: &Policy, t: &TabFacts, pressure: bool) -> bool {
    let unused_for = if pressure {
        policy.min_background_before_discard
    } else {
        policy
            .discard_unused_for
            .max(policy.min_background_before_discard)
    };
    sleeping_allowed(t) && !t.user_input && !t.pinned && t.background_for >= unused_for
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
            pinned: false,
            keep_active: false,
            same_origin_tabs: 1,
            since_probe: None,
            probe_free: false,
            background_for: Duration::from_secs(background_secs),
        }
    }

    /// A policy that discards any tab left for 10 s (`min_background_before_discard`),
    /// whatever the tab count, for tests of how a discard is chosen rather than when
    /// discarding is allowed.
    fn discarding() -> Policy {
        Policy {
            discard_unused_for: Duration::from_secs(10),
            discard_min_tabs: 0,
            ..Policy::default()
        }
    }

    /// `n` background tabs left for `background_secs`, ids from 2, after the active tab 1.
    fn many(n: usize, background_secs: u64) -> Vec<TabFacts> {
        let mut tabs = vec![active(1)];
        tabs.extend((0..n).map(|i| tab(i as TabId + 2, background_secs)));
        tabs
    }

    fn discards(actions: &[Action]) -> Vec<TabId> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Discard(id) => Some(*id),
                _ => None,
            })
            .collect()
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
        let actions = decide(
            &p,
            &[active(1), tab(2, 31), tab(3, 5)],
            Some(0),
            None,
            false,
            false,
        );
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
                keep_active: true,
                ..tab(6, 99)
            },
        ];
        assert_eq!(decide(&p, &tabs, Some(0), None, false, false), vec![]);
        // Nor are they asked about locks when their site is open in other tabs.
        let shared = tabs.map(|t| TabFacts {
            same_origin_tabs: 2,
            ..t
        });
        assert_eq!(decide(&p, &shared, Some(0), None, false, false), vec![]);
    }

    /// A background tab left 99 s whose site is open in another tab, last asked about
    /// its locks `since` seconds ago (`None`: never), with answer `free`.
    fn shared(id: TabId, since: Option<u64>, free: bool) -> TabFacts {
        TabFacts {
            same_origin_tabs: 2,
            since_probe: since.map(Duration::from_secs),
            probe_free: free,
            ..tab(id, 99)
        }
    }

    #[test]
    fn a_tab_whose_site_is_open_elsewhere_is_asked_about_locks_before_it_is_frozen() {
        let p = Policy::default();
        let decide_one = |t: TabFacts| decide(&p, &[active(1), t], Some(0), None, false, false);
        assert_eq!(decide_one(shared(2, None, false)), vec![Action::Probe(2)]);
        // Holding nothing, a moment ago: frozen.
        assert_eq!(
            decide_one(shared(2, Some(2), true)),
            vec![Action::Freeze(2)]
        );
        assert_eq!(
            decide_one(shared(2, Some(5), true)),
            vec![Action::Freeze(2)]
        );
        // That answer is too old to rely on: asked again.
        assert_eq!(decide_one(shared(2, Some(6), true)), vec![Action::Probe(2)]);
        // Not before the freeze delay.
        let young = TabFacts {
            background_for: Duration::from_secs(29),
            ..shared(2, None, false)
        };
        assert_eq!(decide_one(young), vec![]);
    }

    #[test]
    fn a_tab_holding_locks_is_asked_again_only_after_the_retry_time() {
        let p = Policy::default();
        let decide_one = |t: TabFacts| decide(&p, &[active(1), t], Some(0), None, false, false);
        // Busy, or still waiting for the answer: left alone.
        assert_eq!(decide_one(shared(2, Some(1), false)), vec![]);
        assert_eq!(decide_one(shared(2, Some(9 * 60 + 59), false)), vec![]);
        assert_eq!(
            decide_one(shared(2, Some(10 * 60), false)),
            vec![Action::Probe(2)]
        );
    }

    #[test]
    fn a_tab_alone_on_its_site_is_frozen_without_asking() {
        let p = Policy::default();
        let actions = decide(&p, &[active(1), tab(2, 99)], Some(0), None, false, false);
        assert_eq!(actions, vec![Action::Freeze(2)]);
    }

    #[test]
    fn typed_input_does_not_prevent_freezing() {
        let p = Policy::default();
        let tabs = [TabFacts {
            user_input: true,
            ..tab(2, 99)
        }];
        assert_eq!(
            decide(&p, &tabs, Some(0), None, false, false),
            vec![Action::Freeze(2)]
        );
    }

    #[test]
    fn discards_least_recently_used_tab_over_budget() {
        let p = discarding();
        let tabs = [active(1), tab(2, 300), tab(3, 900), tab(4, 60)];
        let actions = decide(&p, &tabs, Some(2 * GIB), None, false, false);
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
        let p = discarding();
        let tabs = [active(1), tab(2, 900)];
        assert!(
            !decide(&p, &tabs, Some(GIB / 2), None, false, false)
                .iter()
                .any(|a| matches!(a, Action::Discard(_)))
        );
        assert!(
            !decide(&p, &tabs, None, None, false, false)
                .iter()
                .any(|a| matches!(a, Action::Discard(_)))
        );
    }

    #[test]
    fn discard_skips_tabs_with_user_input_or_just_left() {
        let p = discarding();
        let tabs = [
            active(1),
            TabFacts {
                user_input: true,
                ..tab(2, 900)
            },
            tab(3, 3),
        ];
        assert!(
            !decide(&p, &tabs, Some(2 * GIB), None, false, false)
                .iter()
                .any(|a| matches!(a, Action::Discard(_)))
        );
    }

    #[test]
    fn multi_tab_origins_are_discarded_not_frozen() {
        let p = discarding();
        let tabs = [
            active(1),
            TabFacts {
                same_origin_tabs: 3,
                ..tab(2, 900)
            },
        ];
        assert_eq!(
            decide(&p, &tabs, Some(2 * GIB), None, false, false),
            vec![Action::Discard(2)]
        );
    }

    #[test]
    fn freezes_sooner_when_over_budget() {
        let p = Policy::default();
        let tabs = [active(1), tab(2, 12)];
        assert!(decide(&p, &tabs, Some(0), None, false, false).is_empty());
        let over = decide(&p, &tabs, Some(2 * GIB), Some(Duration::ZERO), false, false);
        assert!(over.contains(&Action::Freeze(2)), "{over:?}");
    }

    #[test]
    fn compresses_before_discarding_when_possible() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                frozen: true,
                ..tab(2, 900)
            },
        ];
        let actions = decide(&p, &tabs, Some(GIB + 100), None, true, false);
        assert_eq!(
            actions,
            vec![Action::Compress(
                GIB - GIB / 20 * 19 + 100 + COMPRESS_MARGIN
            )]
        );
    }

    #[test]
    fn acts_from_ninety_five_percent_of_the_budget() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                frozen: true,
                ..tab(2, 900)
            },
        ];
        assert!(decide(&p, &tabs, Some(GIB / 20 * 19), None, true, false).is_empty());
        assert_eq!(
            decide(&p, &tabs, Some(GIB / 20 * 19 + 1), None, true, false),
            vec![Action::Compress(1 + COMPRESS_MARGIN)]
        );
    }

    #[test]
    fn discards_when_compression_is_unavailable() {
        let p = discarding();
        let tabs = [
            active(1),
            TabFacts {
                frozen: true,
                ..tab(2, 900)
            },
        ];
        assert_eq!(
            decide(&p, &tabs, Some(2 * GIB), None, false, false),
            vec![Action::Discard(2)]
        );
    }

    #[test]
    fn no_compression_within_budget() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                frozen: true,
                ..tab(2, 900)
            },
        ];
        assert!(decide(&p, &tabs, Some(GIB / 2), None, true, false).is_empty());
    }

    #[test]
    fn no_discard_during_cooldown() {
        let p = discarding();
        let tabs = [active(1), tab(2, 900)];
        let soon = decide(
            &p,
            &tabs,
            Some(2 * GIB),
            Some(Duration::from_secs(2)),
            false,
            false,
        );
        assert!(
            !soon.iter().any(|a| matches!(a, Action::Discard(_))),
            "{soon:?}"
        );
        let later = decide(
            &p,
            &tabs,
            Some(2 * GIB),
            Some(Duration::from_secs(5)),
            false,
            false,
        );
        assert!(later.contains(&Action::Discard(2)), "{later:?}");
    }

    #[test]
    fn compressible_tabs_are_live_background_tabs_left_long_enough() {
        let p = Policy::default();
        assert!(compressible(&p, &tab(2, 35)));
        assert!(!compressible(&p, &tab(2, 34)), "inside the purge window");
        assert!(!compressible(&p, &active(1)));
        for protected in [
            TabFacts {
                audible: true,
                ..tab(2, 99)
            },
            TabFacts {
                loading: true,
                ..tab(2, 99)
            },
            TabFacts {
                discarded: true,
                ..tab(2, 99)
            },
        ] {
            assert!(!compressible(&p, &protected), "{protected:?}");
        }
        // Compression keeps typed input and holds no locks.
        let typed = TabFacts {
            user_input: true,
            same_origin_tabs: 3,
            ..tab(2, 99)
        };
        assert!(compressible(&p, &typed));
    }

    #[test]
    fn renderers_shared_with_a_tab_in_use_are_not_compressible() {
        let tabs = [
            (true, vec![10, 11]),
            (true, vec![12]),
            // An active tab with a frame in renderer 11 (same site as a frame above).
            (false, vec![13, 11]),
            (true, vec![]),
        ];
        assert_eq!(compressible_renderers(&tabs), HashSet::from([10, 12]));
        assert!(compressible_renderers(&[(false, vec![1])]).is_empty());
        assert!(compressible_renderers(&[]).is_empty());
    }

    #[test]
    fn no_tab_is_compressed_before_chromiums_background_purge_can_have_finished() {
        let p = Policy::default();
        assert!(COMPRESS_AFTER > BACKGROUND_PURGE_MAX_DELAY);
        let just_before = TabFacts {
            frozen: true,
            background_for: COMPRESS_AFTER - Duration::from_millis(1),
            ..tab(2, 0)
        };
        let after = TabFacts {
            background_for: COMPRESS_AFTER,
            ..just_before.clone()
        };
        assert!(!compressible(&p, &just_before));
        assert!(compressible(&p, &after));
        // The same wait holds for the shorter discard delay used over budget.
        let short = Policy {
            min_background_before_discard: Duration::from_secs(1),
            ..p
        };
        assert!(!compressible(&short, &just_before));
        // And for a policy that waits longer before discarding.
        let long = Policy {
            min_background_before_discard: COMPRESS_AFTER + Duration::from_secs(5),
            ..p
        };
        assert!(!compressible(&long, &after));
    }

    #[test]
    fn frozen_tabs_are_compressed_once_after_the_purge_window() {
        let frozen = |id, secs| TabFacts {
            frozen: true,
            ..tab(id, secs)
        };
        let tabs = [
            frozen(1, 40),
            frozen(2, 35),
            // Frozen at 30 s, but its purge may still be collecting.
            frozen(3, 30),
            // Frozen over budget after 10 s.
            frozen(4, 12),
            // Not frozen.
            tab(5, 40),
            // Frozen, but playing audio: in use.
            TabFacts {
                audible: true,
                ..frozen(6, 40)
            },
            // The active tab is never compressed.
            TabFacts {
                active: true,
                ..frozen(7, 0)
            },
        ];
        let p = Policy::default();
        assert_eq!(
            compress_after_freeze(&p, &tabs, &HashSet::new()),
            vec![1, 2]
        );
        assert_eq!(
            compress_after_freeze(&p, &tabs, &HashSet::from([1])),
            vec![2]
        );
        assert!(compress_after_freeze(&p, &tabs, &HashSet::from([1, 2])).is_empty());
    }

    #[test]
    fn a_renderer_shared_with_a_tab_inside_its_purge_window_is_not_compressed() {
        let p = Policy::default();
        // Tab 2 was hidden long ago; tab 3 of the same site just now, so their shared
        // renderer 11 only now became hidden and has its purge ahead of it.
        let tabs = [
            (tab(2, 600), vec![10, 11]),
            (tab(3, 5), vec![11]),
            (active(1), vec![12]),
        ];
        let flagged: Vec<(bool, Vec<u32>)> = tabs
            .iter()
            .map(|(t, r)| (compressible(&p, t), r.clone()))
            .collect();
        assert_eq!(compressible_renderers(&flagged), HashSet::from([10]));
    }

    #[test]
    fn over_budget_tabs_inside_the_purge_window_are_frozen_or_discarded_not_compressed() {
        let p = discarding();
        let tabs = [active(1), tab(2, 12), tab(3, 20)];
        // The shell allows compressing only while some tab is compressible.
        let can_compress = tabs.iter().any(|t| compressible(&p, t));
        assert!(!can_compress);
        let actions = decide(&p, &tabs, Some(2 * GIB), None, can_compress, false);
        assert!(actions.contains(&Action::Freeze(2)), "{actions:?}");
        assert!(actions.contains(&Action::Discard(3)), "{actions:?}");
        assert!(!actions.iter().any(|a| matches!(a, Action::Compress(_))));
    }

    #[test]
    fn frame_identifiers_carry_the_client_id_in_hex() {
        assert_eq!(
            frame_client_id("A-90003848EDE92CFCFD0C1F63800B303D"),
            Some(10)
        );
        assert_eq!(frame_client_id("1F-C73F"), Some(31));
        assert_eq!(frame_client_id("6"), None);
        assert_eq!(frame_client_id("6-"), None);
        assert_eq!(frame_client_id("-C73F"), None);
        assert_eq!(frame_client_id("Z-C73F"), None);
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
        let p = discarding();
        let tabs = [
            active(1),
            TabFacts {
                frozen: true,
                ..tab(2, 900)
            },
        ];
        assert_eq!(
            decide(&p, &tabs, Some(2 * GIB), None, false, false),
            vec![Action::Discard(2)]
        );
    }

    #[test]
    fn discards_only_tabs_unused_for_the_whole_threshold() {
        let p = Policy::default();
        let just_under = DISCARD_UNUSED_FOR.as_secs() - 1;
        let tabs = many(DISCARD_MIN_TABS, just_under);
        assert_eq!(
            discards(&decide(&p, &tabs, Some(2 * GIB), None, false, false)),
            Vec::<TabId>::new()
        );
        let mut tabs = tabs;
        tabs[5].background_for = DISCARD_UNUSED_FOR;
        let id = tabs[5].id;
        assert_eq!(
            discards(&decide(&p, &tabs, Some(2 * GIB), None, false, false)),
            vec![id]
        );
    }

    #[test]
    fn discards_nothing_while_few_tabs_are_open() {
        let p = Policy::default();
        let unused = DISCARD_UNUSED_FOR.as_secs() * 2;
        // One active tab plus background tabs: one short of the minimum, then exactly it.
        let few = many(DISCARD_MIN_TABS - 2, unused);
        assert_eq!(few.len(), DISCARD_MIN_TABS - 1);
        assert_eq!(
            discards(&decide(&p, &few, Some(2 * GIB), None, false, false)),
            Vec::<TabId>::new()
        );
        let enough = many(DISCARD_MIN_TABS - 1, unused);
        assert_eq!(
            discards(&decide(&p, &enough, Some(2 * GIB), None, false, false)).len(),
            1
        );
    }

    #[test]
    fn discarded_tabs_count_towards_the_minimum() {
        let p = discarding();
        let p = Policy {
            discard_min_tabs: 4,
            ..p
        };
        let gone = |id| TabFacts {
            discarded: true,
            ..tab(id, 900)
        };
        let tabs = [active(1), tab(2, 900), gone(3), gone(4)];
        assert_eq!(
            discards(&decide(&p, &tabs, Some(2 * GIB), None, false, false)),
            vec![2]
        );
    }

    #[test]
    fn never_discards_pinned_tabs_but_freezes_and_compresses_them() {
        let p = discarding();
        let pinned = TabFacts {
            pinned: true,
            ..tab(2, 900)
        };
        let tabs = [active(1), pinned.clone()];
        let actions = decide(&p, &tabs, Some(2 * GIB), None, false, false);
        assert_eq!(discards(&actions), Vec::<TabId>::new());
        assert!(actions.contains(&Action::Freeze(2)), "{actions:?}");
        assert!(compressible(&p, &pinned));
        let frozen = TabFacts {
            frozen: true,
            ..pinned
        };
        assert_eq!(
            compress_after_freeze(&p, &[frozen], &HashSet::new()),
            vec![2]
        );
    }

    #[test]
    fn leaves_tabs_kept_active_alone() {
        let p = discarding();
        let kept = TabFacts {
            keep_active: true,
            ..tab(2, 900)
        };
        let tabs = [active(1), kept.clone()];
        assert_eq!(decide(&p, &tabs, Some(0), None, false, false), vec![]);
        assert_eq!(decide(&p, &tabs, Some(2 * GIB), None, false, false), vec![]);
        assert!(!compressible(&p, &kept));
        let frozen = TabFacts {
            frozen: true,
            ..kept
        };
        assert_eq!(
            compress_after_freeze(&p, &[frozen], &HashSet::new()),
            Vec::<TabId>::new()
        );
    }

    #[test]
    fn under_system_pressure_discards_whatever_the_age_and_tab_count() {
        let p = Policy::default();
        let tabs = [active(1), tab(2, 60), tab(3, 600), tab(4, 5)];
        // Within budget and without pressure: nothing to discard.
        assert_eq!(
            discards(&decide(&p, &tabs, Some(0), None, false, false)),
            Vec::<TabId>::new()
        );
        // Pressure acts even within the budget, on the tab left longest.
        assert_eq!(
            discards(&decide(&p, &tabs, Some(0), None, false, true)),
            vec![3]
        );
        // Compression still comes first when it is possible.
        let actions = decide(&p, &tabs, Some(0), None, true, true);
        assert!(
            actions.iter().any(|a| matches!(a, Action::Compress(_))),
            "{actions:?}"
        );
        assert_eq!(discards(&actions), Vec::<TabId>::new());
    }

    #[test]
    fn under_system_pressure_protected_tabs_stay() {
        let p = Policy::default();
        let tabs = [
            active(1),
            TabFacts {
                pinned: true,
                ..tab(2, 900)
            },
            TabFacts {
                keep_active: true,
                ..tab(3, 900)
            },
            TabFacts {
                user_input: true,
                ..tab(4, 900)
            },
            tab(5, 3),
        ];
        assert_eq!(
            discards(&decide(&p, &tabs, Some(2 * GIB), None, false, true)),
            Vec::<TabId>::new()
        );
    }
}
