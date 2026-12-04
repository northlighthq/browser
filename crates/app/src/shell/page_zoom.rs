//! Page zoom as Chromium keeps it: one level per host, shared by the tabs of a session.
//!
//! Chromium remembers the zoom of every host it was changed on (`HostZoomMap`) and, for
//! a session with a directory, writes that list to the session's `Preferences` file
//! (`partition.per_host_zoom_levels`, host names in plain text). A list of the sites the
//! user visited is browsing data, which stays in memory (`docs/adr/0003-*`): the browser
//! watches the preference and resets it whenever Chromium writes it. Chromium reads the
//! preference only when the session starts, so its in-memory levels stay and a site
//! keeps its zoom until the browser closes.
//!
//! The same change tells the browser that a page's zoom changed outside its own commands
//! (Ctrl+wheel, another tab of the same host, a navigation to a zoomed host), so the
//! tabs' recorded levels and the address bar's percentage follow Chromium's.

use super::*;

/// Chromium's per-host zoom levels (`prefs::kPartitionPerHostZoomLevels`).
const PER_HOST_ZOOM: &str = "partition.per_host_zoom_levels";

/// Difference below which two zoom levels are the same (levels come back from CEF as
/// computed doubles).
const SAME_LEVEL: f64 = 1e-6;

/// Watches the per-host zoom of `session`'s request context and removes any levels an
/// earlier run left in its `Preferences` file. Must run on the UI thread once the
/// context is initialized.
pub(super) fn watch_zoom(context: &RequestContext, session: Session) {
    let mut observer = ZoomObserver::new(session);
    let registration =
        context.add_preference_observer(Some(&CefString::from(PER_HOST_ZOOM)), Some(&mut observer));
    match registration {
        Some(registration) => {
            with_shell(|s| s.zoom_watches.insert(session, registration));
        }
        None => eprintln!(
            "warning: cannot watch {PER_HOST_ZOOM}; page zoom of {session:?} may be written to its Preferences file"
        ),
    }
    forget_saved_levels(context);
}

/// Resets the per-host zoom preference of `context` if it holds any level.
fn forget_saved_levels(context: &RequestContext) {
    let name = CefString::from(PER_HOST_ZOOM);
    let saved = context
        .preference(Some(&name))
        .and_then(|v| v.dictionary())
        .is_some_and(|d| d.size() > 0);
    if saved && let Err(e) = reset_preference(context, PER_HOST_ZOOM) {
        eprintln!("error: {e}; page zoom of visited sites stays in the Preferences file");
    }
}

wrap_preference_observer! {
    struct ZoomObserver {
        session: Session,
    }

    impl PreferenceObserver {
        // Runs on the UI thread, inside Chromium's preference update: the reset and the
        // tab updates run as a task of their own.
        fn on_preference_changed(&self, _name: Option<&CefString>) {
            let mut task = ZoomChangedTask::new(self.session);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a page zoom change to the UI thread");
            }
        }
    }
}

wrap_task! {
    struct ZoomChangedTask {
        session: Session,
    }

    impl Task {
        fn execute(&self) {
            let context = match self.session {
                Session::Default => request_context_get_global_context(),
                session => with_shell(|s| s.contexts.get(&session).cloned()),
            };
            // The session ended meanwhile.
            let Some(context) = context else {
                return;
            };
            forget_saved_levels(&context);
            let session = self.session;
            refresh_zoom(|e| e.session == session);
        }
    }
}

/// Reads the zoom level Chromium applies to every tab `which` selects and records the
/// ones that changed; the address bar and plugins hear of the changes.
pub(super) fn refresh_zoom(which: impl Fn(&TabEntry) -> bool) {
    let browsers: Vec<(TabId, Browser)> = with_shell(|s| {
        s.entries
            .iter()
            .filter(|(_, e)| which(e))
            .filter_map(|(&id, e)| Some((id, e.browser.clone()?)))
            .collect()
    });
    let levels: Vec<(TabId, f64)> = browsers
        .iter()
        .filter_map(|(id, b)| Some((*id, b.host()?.zoom_level())))
        .collect();
    let changed: Vec<(TabId, f64)> = with_shell(|s| {
        levels
            .into_iter()
            .filter(|&(id, level)| {
                s.entries
                    .get_mut(&id)
                    .filter(|e| (e.zoom - level).abs() > SAME_LEVEL)
                    .map(|e| e.zoom = level)
                    .is_some()
            })
            .collect()
    });
    if changed.is_empty() {
        return;
    }
    push_state();
    for (tab, level) in changed {
        emit(EventKind::NavigationZoomChanged, || {
            Event::NavigationZoomChanged {
                tab,
                // Bounded by Chromium's zoom range (25 % to 500 %).
                percent: zoom::percent(level).round() as u32,
            }
        });
    }
}

/// Reads the zoom of the tab showing `browser` again (after a navigation).
pub(super) fn refresh_tab_zoom(browser: &Browser) {
    let id = browser.identifier();
    refresh_zoom(|e| e.browser.as_ref().is_some_and(|b| b.identifier() == id));
}
