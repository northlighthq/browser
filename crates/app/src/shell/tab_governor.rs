//! The governor's glue: every few seconds, collect facts about the tabs, ask the policy
//! (see `governor`) what to do, and freeze, compress or discard background tabs.
//!
//! Freezing goes through DevTools' Page Lifecycle states. Compressing asks the memory
//! thread to reclaim the renderers' cgroups (Linux only, see `memstat`); its effect is
//! judged from the next measurements, and if it freed too little the governor discards
//! instead for a while. A frozen tab's renderers are also compressed under budget, once
//! Chromium's background purge is over (see `governor::compress_after_freeze`).

use super::*;

/// How often the governor re-evaluates background tabs.
const GOVERNOR_INTERVAL_MS: i64 = 2000;

/// How often the memory thread measures the browser's processes.
#[cfg(target_os = "linux")]
const MEMORY_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

/// Time for a compression request to show up in the measurement before judging it.
const COMPRESS_COOLDOWN: Duration = Duration::from_secs(6);

/// After a compression frees too little, discarding is used for this long instead.
const COMPRESS_BACKOFF: Duration = Duration::from_secs(60);

/// Starts renderer placement and memory measurement, which the memory budget needs.
/// Without a monitor the governor still freezes background tabs but never compresses
/// or discards them.
#[cfg(target_os = "linux")]
pub(super) fn memory_monitor() -> Option<Monitor> {
    if let Some(scope) = scope::current()
        && let Err(e) = scope::spawn_placement(scope)
    {
        eprintln!("warning: {e}; renderers stay in the browser's cgroup");
    }
    match memstat::spawn(MEMORY_SAMPLE_INTERVAL) {
        Ok(monitor) => Some(monitor),
        Err(e) => {
            eprintln!("warning: {e}; the memory budget is disabled");
            None
        }
    }
}

/// The memory budget relies on cgroups, `memory.reclaim` and zram, which only Linux
/// has; elsewhere the feature does not exist rather than being reported as missing.
#[cfg(not(target_os = "linux"))]
pub(super) fn memory_monitor() -> Option<Monitor> {
    None
}

/// Stands in for `memstat::Monitor` where there is no memory budget. It has no values,
/// so the compiler knows the code that uses a monitor never runs there.
#[cfg(not(target_os = "linux"))]
pub(super) enum Monitor {}

#[cfg(not(target_os = "linux"))]
impl Monitor {
    fn request_reclaim(&self, _bytes: u64, _renderers: HashSet<u32>) {
        match *self {}
    }

    fn compress_renderers(&self, _renderers: HashSet<u32>) {
        match *self {}
    }

    fn governed(&self) -> Option<u64> {
        match *self {}
    }

    fn reclaim_available(&self) -> bool {
        match *self {}
    }

    fn under_pressure(&self) -> bool {
        match *self {}
    }
}

/// Moves a page to a Page Lifecycle state ("frozen" or "active") through DevTools.
pub(super) fn set_lifecycle_state(browser: &Browser, state: &str) {
    devtools(browser, "Page.setWebLifecycleState", &[("state", state)]);
}

/// Sends a DevTools command to a page without waiting for its result.
pub(super) fn devtools(browser: &Browser, method: &str, params: &[(&str, &str)]) {
    let Some(host) = browser.host() else {
        return;
    };
    let Some(mut dict) = dictionary_value_create() else {
        eprintln!("error: cannot create DevTools parameters for {method}");
        return;
    };
    for (key, value) in params {
        dict.set_string(Some(&CefString::from(*key)), Some(&CefString::from(*value)));
    }
    if host.execute_dev_tools_method(0, Some(&CefString::from(method)), Some(&mut dict)) == 0 {
        eprintln!("error: DevTools command {method} failed");
    }
}

/// Whether compressing memory may be tried now: zram is available, some tab may be
/// compressed (see `governor::compressible`; frozen tabs are coldest, but throttled
/// background tabs of a multi-tab site qualify too), the previous request had time to
/// take effect, and it actually freed memory. Requests target the renderers of those
/// tabs, so none is made while only tabs just left are in the background.
fn can_compress(s: &mut Shell, facts: &[TabFacts], used: Option<u64>, now: Instant) -> bool {
    if !s.memory.as_ref().is_some_and(Monitor::reclaim_available)
        || !facts.iter().any(|f| governor::compressible(&s.policy, f))
    {
        return false;
    }
    if s.compress_backoff_until.is_some_and(|until| now < until) {
        return false;
    }
    if let Some((at, before, requested)) = s.last_compress {
        if now.duration_since(at) < COMPRESS_COOLDOWN {
            return false;
        }
        // Freed less than a quarter of the request: the kernel has no more cold
        // memory to give, so fall back to discarding for a while.
        let freed = before.saturating_sub(used.unwrap_or(before));
        s.last_compress = None;
        if freed < requested / 4 {
            s.compress_backoff_until = Some(now + COMPRESS_BACKOFF);
            return false;
        }
    }
    true
}

/// Renderer client ids of every frame of a browser (see `governor::frame_client_id`).
fn frame_renderers(browser: &Browser) -> Vec<u32> {
    let mut ids = CefStringList::new();
    browser.frame_identifiers(Some(&mut ids));
    ids.into_iter()
        .filter_map(|id| governor::frame_client_id(&id))
        .collect()
}

pub(super) fn schedule_governor() {
    let mut task = GovernorTask::new();
    if post_delayed_task(ThreadId::UI, Some(&mut task), GOVERNOR_INTERVAL_MS) != 1 {
        eprintln!("error: cannot schedule the tab governor");
    }
}

/// How long a tab counts as playing audio after it last sounded, when the browser can
/// tell (`contents::is_audible`): pauses between tracks or in a call keep it awake.
const AUDIBLE_GRACE: Duration = Duration::from_secs(60);

/// With the patched libcef, asks Chromium whether the tabs that started an audio stream
/// sound now: updates their speaker icon and when they last sounded. A tab that sounded
/// keeps being asked until it is silent, also after it navigated.
fn poll_audible(now: Instant) {
    if !contents::can_tell_audible() {
        return;
    }
    let tabs: Vec<(TabId, i32)> = with_shell(|s| {
        s.entries
            .iter()
            .filter(|(_, e)| (e.played_audio || e.audible) && !e.discarded_in_place)
            .filter_map(|(&id, e)| Some((id, e.browser.as_ref()?.identifier())))
            .collect()
    });
    let mut changed = false;
    for (tab, browser_id) in tabs {
        let Some(audible) = contents::is_audible(browser_id) else {
            continue;
        };
        let flipped = with_shell(|s| {
            let entry = s.entries.get_mut(&tab)?;
            if audible {
                entry.last_audible = Some(now);
            }
            let flipped = entry.audible != audible;
            entry.audible = audible;
            Some(flipped)
        });
        if flipped == Some(true) {
            changed = true;
            emit(EventKind::TabAudible, || Event::TabAudible { tab, audible });
        }
    }
    if changed {
        push_state();
    }
}

/// Collects tab facts, asks the policy what to do and applies it.
fn govern() {
    let now = Instant::now();
    expire_lock_probes(now);
    poll_audible(now);
    let decided = with_shell(|s| {
        if s.closing {
            return None;
        }
        // Pages share locks and storage only within one session.
        let mut origins: HashMap<(Session, &str), usize> = HashMap::new();
        for entry in s.entries.values() {
            if let Some(origin) = governor::origin(&entry.url) {
                *origins.entry((entry.session, origin)).or_default() += 1;
            }
        }
        let shown = s.shown_tabs();
        let facts: Vec<TabFacts> = s
            .entries
            .iter()
            .map(|(&id, e)| {
                let (since_probe, probe_free) = e
                    .lock_probe
                    .as_ref()
                    .map_or((None, false), |p| p.facts(now));
                TabFacts {
                    id,
                    // Every window's shown tab, and the other page of its split view.
                    active: shown.contains(&id),
                    frozen: e.frozen,
                    // A crashed page has no renderer left to freeze, compress or discard.
                    discarded: e.discarded() || e.discarding || e.discarded_in_place || e.crashed,
                    audible: if contents::can_tell_audible() {
                        e.last_audible
                            .is_some_and(|at| now.duration_since(at) < AUDIBLE_GRACE)
                    } else {
                        e.played_audio
                    },
                    loading: e.loading || e.browser.is_none(),
                    user_input: e.user_input,
                    pinned: e.pinned,
                    keep_active: e.keep_active,
                    same_origin_tabs: governor::origin(&e.url)
                        .and_then(|o| origins.get(&(e.session, o)).copied())
                        .unwrap_or(1),
                    since_probe,
                    probe_free,
                    background_for: e
                        .background_since
                        .map_or(Duration::ZERO, |since| now.duration_since(since)),
                }
            })
            .collect();
        let used = s.memory.as_ref().and_then(Monitor::governed);
        let since_last_discard = s.last_discard.map(|at| now.duration_since(at));
        let can_compress = can_compress(s, &facts, used, now);
        let pressure = s.memory.as_ref().is_some_and(Monitor::under_pressure);
        let actions = governor::decide(
            &s.policy,
            &facts,
            used,
            since_last_discard,
            can_compress,
            pressure,
        );
        // A tab compressed after it was frozen is compressed again only after its next
        // freeze; its frames are asked for once the state is no longer borrowed.
        s.compressed_frozen.retain(|id| {
            facts
                .iter()
                .any(|f| f.id == *id && f.frozen && !f.discarded)
        });
        let mut freeze_compress = None;
        if s.memory.as_ref().is_some_and(Monitor::reclaim_available) {
            let ids = governor::compress_after_freeze(&s.policy, &facts, &s.compressed_frozen);
            if !ids.is_empty() {
                // The chosen tabs, and the tabs that keep the renderers they share
                // (in use, or not compressible yet); other compressible tabs neither add
                // a renderer nor protect one.
                let mut tabs: Vec<(bool, Browser)> = facts
                    .iter()
                    .filter_map(|f| {
                        let chosen = ids.contains(&f.id);
                        if !chosen && governor::compressible(&s.policy, f) {
                            return None;
                        }
                        Some((chosen, s.entries.get(&f.id)?.browser.clone()?))
                    })
                    .collect();
                // The UI pages' renderers are never compressed.
                tabs.extend(
                    s.windows
                        .values()
                        .filter_map(|win| Some((false, win.ui_browser.clone()?))),
                );
                s.compressed_frozen.extend(ids);
                freeze_compress = Some(tabs);
            }
        }
        let mut work = Vec::new();
        // Workers are stopped only once their discarded page is gone: a page that is
        // still closing can send one more request and restart its worker. A page
        // discarded in place is asked to go at once, so its worker is stopped at the
        // next tick.
        let mut stop_workers = Vec::new();
        let mut waiting = Vec::new();
        for id in std::mem::take(&mut s.worker_stops) {
            match s.entries.get(&id) {
                Some(e) if e.discarding => waiting.push(id),
                Some(e) if e.discarded() || e.discarded_in_place => {
                    let live: Vec<&str> = s
                        .entries
                        .values()
                        .filter(|other| {
                            other.browser.is_some()
                                && !other.discarding
                                && !other.discarded_in_place
                                && other.session == Session::Default
                        })
                        .map(|other| other.url.as_str())
                        .collect();
                    stop_workers.extend(s.workers.to_stop_on_discard(&e.url, &live));
                }
                // Closed, or reopened by the user in the meantime.
                _ => {}
            }
        }
        s.worker_stops = waiting;
        let mut compress = None;
        for action in actions {
            let id = match action {
                Action::Freeze(id) | Action::Discard(id) | Action::Probe(id) => id,
                Action::Compress(bytes) => {
                    if s.memory.is_some() {
                        // Their frames are asked for once the state is no longer borrowed.
                        let mut tabs: Vec<(bool, Browser)> = facts
                            .iter()
                            .filter_map(|f| {
                                let browser = s.entries.get(&f.id)?.browser.clone()?;
                                Some((governor::compressible(&s.policy, f), browser))
                            })
                            .collect();
                        tabs.extend(
                            s.windows
                                .values()
                                .filter_map(|win| Some((false, win.ui_browser.clone()?))),
                        );
                        compress = Some((bytes, tabs));
                        s.last_compress = Some((now, used.unwrap_or(0), bytes));
                    }
                    continue;
                }
            };
            let Some(entry) = s.entries.get_mut(&id) else {
                continue;
            };
            let Some(browser) = entry.browser.clone() else {
                continue;
            };
            match action {
                Action::Freeze(_) => entry.frozen = true,
                Action::Discard(_) => {
                    // A patched libcef discards the page in place (see `discard`).
                    if contents::can_discard_in_place() {
                        entry.discarded_in_place = true;
                        entry.frozen = false;
                        entry.lock_probe = None;
                        entry.played_audio = false;
                        entry.last_audible = None;
                    } else {
                        entry.discarding = true;
                    }
                    s.last_discard = Some(now);
                    // The DevTools session on the UI browser sees the workers of the
                    // default session only; stopping by origin there would hit that
                    // session's worker, not this tab's. Other sessions' workers are
                    // left to Chromium's idle timeout.
                    if entry.session == Session::Default {
                        s.worker_stops.push(id);
                    }
                }
                Action::Compress(_) | Action::Probe(_) => {}
            }
            work.push((action, browser));
        }
        Some((
            work,
            stop_workers,
            // The UI page that follows the service workers stops them.
            s.worker_observer.and_then(|w| s.win(w).ui_browser.clone()),
            compress,
            freeze_compress,
        ))
    });

    if let Some((work, stop_workers, ui_browser, compress, freeze_compress)) = decided {
        if let Some(tabs) = freeze_compress {
            let tabs: Vec<(bool, Vec<u32>)> = tabs
                .iter()
                .map(|(chosen, browser)| (*chosen, frame_renderers(browser)))
                .collect();
            let renderers = governor::compressible_renderers(&tabs);
            if !renderers.is_empty() {
                with_shell(|s| {
                    if let Some(monitor) = &s.memory {
                        monitor.compress_renderers(renderers);
                    }
                });
            }
        }
        if let Some((bytes, tabs)) = compress {
            let tabs: Vec<(bool, Vec<u32>)> = tabs
                .iter()
                .map(|(compressible, browser)| (*compressible, frame_renderers(browser)))
                .collect();
            let renderers = governor::compressible_renderers(&tabs);
            with_shell(|s| {
                if let Some(monitor) = &s.memory {
                    monitor.request_reclaim(bytes, renderers);
                }
            });
        }
        let changed = work.iter().any(|(a, _)| !matches!(a, Action::Probe(_)));
        for (action, browser) in work {
            match action {
                Action::Freeze(tab) => {
                    set_lifecycle_state(&browser, "frozen");
                    emit(EventKind::TabSlept, || Event::TabSlept { tab });
                }
                Action::Discard(tab) => {
                    discard(tab, &browser);
                    emit(EventKind::TabDiscarded, || Event::TabDiscarded { tab });
                }
                Action::Probe(tab) => start_lock_probe(tab, &browser, now),
                Action::Compress(_) => {}
            }
        }
        if let Some(ui) = &ui_browser {
            for version in &stop_workers {
                devtools(ui, "ServiceWorker.stopWorker", &[("versionId", version)]);
            }
        }
        if changed {
            push_state();
        }
        schedule_governor();
    }
}

/// Discards `tab`'s page. With a patched libcef the page is discarded in place: its
/// renderer goes and its history, scroll position and form contents stay, and its
/// DevTools close as when the browser closes. Otherwise, or if that fails, the browser
/// is closed, forced: closing skips beforeunload, which would block an unattended
/// discard (tabs with typed input are never discarded, see the governor policy).
fn discard(tab: TabId, browser: &Browser) {
    let in_place = with_shell(|s| s.entries.get(&tab).is_some_and(|e| e.discarded_in_place));
    if in_place {
        match contents::discard_in_place(browser.identifier()) {
            Some(true) => {
                close_devtools(tab);
                return;
            }
            refused => {
                eprintln!(
                    "warning: cannot discard tab {tab} in place ({refused:?}); closing its browser instead"
                );
                with_shell(|s| {
                    if let Some(entry) = s.entries.get_mut(&tab) {
                        entry.discarded_in_place = false;
                        entry.discarding = true;
                    }
                });
            }
        }
    }
    if let Some(host) = browser.host() {
        host.close_browser(1);
    }
}

/// Sets the memory budget from the settings and applies it at the next governor tick.
#[cfg(target_os = "linux")]
pub(super) fn set_memory_budget(mib: Option<u64>) -> Result<(), String> {
    if mib.is_some_and(|m| m < settings::MIN_MEMORY_BUDGET_MB) {
        return Err(format!(
            "cannot set a memory budget below {} MiB",
            settings::MIN_MEMORY_BUDGET_MB
        ));
    }
    with_shell(|s| {
        s.memory_budget_mb = mib;
        s.policy.budget_bytes = mib.map_or(Policy::default().budget_bytes, |m| m * 1024 * 1024);
    });
    settings_changed(Setting::MemoryBudget)
}

/// The memory budget exists only on Linux (see `memory_monitor`).
#[cfg(not(target_os = "linux"))]
pub(super) fn set_memory_budget(_mib: Option<u64>) -> Result<(), String> {
    Err(format!(
        "there is no memory budget on {}",
        std::env::consts::OS
    ))
}

wrap_task! {
    struct GovernorTask {}

    impl Task {
        fn execute(&self) {
            govern();
        }
    }
}
