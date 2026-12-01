//! Background tabs: freezing, discarding and their service workers.

use super::*;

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

/// Follows service worker versions through the DevTools `ServiceWorker` domain on the
/// UI browser, which reports the workers of every origin in the profile (see
/// `workers`). Without it, discarding a tab leaves its running worker to Chromium's
/// idle timeout.
pub(super) fn follow_service_workers(ui: &Browser) {
    let Some(host) = ui.host() else {
        eprintln!(
            "warning: no host for the browser UI; service workers of discarded tabs are left running"
        );
        return;
    };
    let mut observer = UiDevToolsObserver::new();
    let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) else {
        eprintln!(
            "warning: cannot observe DevTools events; service workers of discarded tabs are left running"
        );
        return;
    };
    with_shell(|s| s.worker_observer = Some(registration));
    devtools(ui, "ServiceWorker.enable", &[]);
}

wrap_dev_tools_message_observer! {
    pub(super) struct UiDevToolsObserver {}

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            let (top_bar, surface, dock_part) = with_shell(|s| {
                let top_bar = s.top_bar_request == Some(message_id);
                if top_bar {
                    s.top_bar_request = None;
                }
                let surface = s.surface_request == Some(message_id);
                if surface {
                    s.surface_request = None;
                }
                let header = s.dock.header_request == Some(message_id);
                if header {
                    s.dock.header_request = None;
                }
                let splitter = s.dock.splitter_request == Some(message_id);
                if splitter {
                    s.dock.splitter_request = None;
                }
                (top_bar, surface, (header || splitter).then_some(if header { "header" } else { "splitter" }))
            });
            if let Some(part) = dock_part {
                // `openDockHeader` and `openDockSplitter` return whether the window opened.
                let opened = success == 1
                    && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
                        .is_ok_and(|v| v["result"]["value"] == true);
                if !opened {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("error: the browser UI could not open the dock's {part}: {detail}");
                }
                return;
            }
            if surface {
                let opened = success == 1
                    && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
                        .is_ok_and(|v| v["result"]["value"] == true);
                if !opened {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("warning: the browser UI could not open its menu surface: {detail}; menus are native");
                }
                return;
            }
            if top_bar {
                // `openTopBar` returns whether the window opened (see `ensure_top_bar`).
                let opened = success == 1
                    && serde_json::from_slice::<serde_json::Value>(result.unwrap_or_default())
                        .is_ok_and(|v| v["result"]["value"] == true);
                if !opened {
                    let detail = String::from_utf8_lossy(result.unwrap_or_default());
                    eprintln!("error: the browser UI could not open the top bar: {detail}");
                }
                return;
            }
            if success == 0 {
                let detail = String::from_utf8_lossy(result.unwrap_or_default());
                eprintln!("error: DevTools command on the browser UI failed: {detail}");
            }
        }

        fn on_dev_tools_event(&self, _browser: Option<&mut Browser>, method: Option<&CefString>, params: Option<&[u8]>) {
            if method.is_some_and(|m| m.to_string() == "ServiceWorker.workerVersionUpdated")
                && let Err(e) = with_shell(|s| s.workers.update(params.unwrap_or_default()))
            {
                eprintln!("error: {e}");
            }
        }
    }
}

/// Whether compressing memory may be tried now: zram is available, some tab may be
/// compressed (see `governor::compressible`; frozen tabs are coldest, but throttled
/// background tabs of a multi-tab site qualify too), the previous request had time to
/// take effect, and it actually freed memory. Requests target the renderers of those
/// tabs, so none is made while only tabs just left are in the background.
pub(super) fn can_compress(
    s: &mut Shell,
    facts: &[TabFacts],
    used: Option<u64>,
    now: Instant,
) -> bool {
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
pub(super) fn frame_renderers(browser: &Browser) -> Vec<u32> {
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

/// Collects tab facts, asks the policy what to do and applies it.
pub(super) fn govern() {
    let now = Instant::now();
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
        let active = s.tabs.active();
        let facts: Vec<TabFacts> = s
            .entries
            .iter()
            .map(|(&id, e)| TabFacts {
                id,
                // The tab shown in split view is on screen too.
                active: active == Some(id) || s.split == Some(id),
                frozen: e.frozen,
                discarded: e.discarded() || e.discarding,
                audible: e.played_audio,
                loading: e.loading || e.browser.is_none(),
                user_input: e.user_input,
                same_origin_tabs: governor::origin(&e.url)
                    .and_then(|o| origins.get(&(e.session, o)).copied())
                    .unwrap_or(1),
                background_for: e
                    .background_since
                    .map_or(Duration::ZERO, |since| now.duration_since(since)),
            })
            .collect();
        let used = s.memory.as_ref().and_then(Monitor::governed);
        let since_last_discard = s.last_discard.map(|at| now.duration_since(at));
        let can_compress = can_compress(s, &facts, used, now);
        let actions = governor::decide(&s.policy, &facts, used, since_last_discard, can_compress);
        let mut work = Vec::new();
        // Workers are stopped only once their discarded page is gone: a page that is
        // still closing can send one more request and restart its worker.
        let mut stop_workers = Vec::new();
        let mut waiting = Vec::new();
        for id in std::mem::take(&mut s.worker_stops) {
            match s.entries.get(&id) {
                Some(e) if e.discarding => waiting.push(id),
                Some(e) if e.discarded() => {
                    let live: Vec<&str> = s
                        .entries
                        .values()
                        .filter(|other| {
                            other.browser.is_some()
                                && !other.discarding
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
        for action in actions {
            let id = match action {
                Action::Freeze(id) | Action::Discard(id) => id,
                Action::Compress(bytes) => {
                    if let Some(monitor) = &s.memory {
                        let mut tabs: Vec<(bool, Vec<u32>)> = facts
                            .iter()
                            .filter_map(|f| {
                                let browser = s.entries.get(&f.id)?.browser.as_ref()?;
                                Some((
                                    governor::compressible(&s.policy, f),
                                    frame_renderers(browser),
                                ))
                            })
                            .collect();
                        if let Some(ui) = &s.ui_browser {
                            tabs.push((false, frame_renderers(ui)));
                        }
                        monitor.request_reclaim(bytes, governor::compressible_renderers(&tabs));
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
                    entry.discarding = true;
                    s.last_discard = Some(now);
                    // The DevTools session on the UI browser sees the workers of the
                    // default session only; stopping by origin there would hit that
                    // session's worker, not this tab's. Other sessions' workers are
                    // left to Chromium's idle timeout.
                    if entry.session == Session::Default {
                        s.worker_stops.push(id);
                    }
                }
                Action::Compress(_) => {}
            }
            work.push((action, browser));
        }
        Some((work, stop_workers, s.ui_browser.clone()))
    });

    if let Some((work, stop_workers, ui_browser)) = decided {
        let changed = !work.is_empty();
        for (action, browser) in work {
            match action {
                Action::Freeze(tab) => {
                    set_lifecycle_state(&browser, "frozen");
                    emit(EventKind::TabSlept, || Event::TabSlept { tab });
                }
                // Forced close: skips beforeunload, which would block an unattended discard.
                // Tabs with typed input are never discarded (see the governor policy).
                Action::Discard(tab) => {
                    if let Some(host) = browser.host() {
                        host.close_browser(1);
                    }
                    emit(EventKind::TabDiscarded, || Event::TabDiscarded { tab });
                }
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
