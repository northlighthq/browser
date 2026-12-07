//! Commands on the active page: navigating, finding, zooming, and the address bar's
//! suggestions.

use super::*;

/// Opens or searches what was typed in the address bar, in the active tab.
pub(super) fn navigate(w: WindowId, input: String) -> Result<(), String> {
    // A plugin's keyword input is the plugin's: its first row, never the typed text.
    #[cfg(target_os = "linux")]
    {
        let hidden = with_shell(|s| super::super::plugin_omnibox::typing_is_hidden(s, w));
        if let Some(chosen) = super::super::plugin_omnibox::enter(w, &input, hidden) {
            if let Some(url) = chosen? {
                load_in_active_tab(w, &url);
            }
            return Ok(());
        }
    }
    with_shell(|s| {
        let engine = default_engine(s);
        let template = Template::parse(engine.search_url)
            .map_err(|e| format!("cannot search with {}: the search URL {e}", engine.name))?;
        omnibox::resolve(&input, template, &s.custom_engines).map_err(|refused| {
            // Shown to the user: the input is neither opened nor searched. The input
            // itself is not repeated, in the notice or in the log.
            let message = refused.to_string();
            s.notices.push(
                Level::Error,
                Topic::Address,
                format!("{}{}.", message[..1].to_uppercase(), &message[1..]),
            );
            format!("address bar input refused: {message}")
        })
    })
    .inspect_err(|_| push_state())
    .map(|resolved| {
        if let Some(url) = resolved {
            // Search's results pages load once the tab's skin is in place.
            if super::super::search_skin::prepare(w, &url) {
                focus_active_tab(w);
            } else {
                load_in_active_tab(w, &url);
            }
        }
    })
}

/// Reloads `browser`'s page. When its tab shows the browser's own page in place of its
/// address (the error page), the address is loaded again instead, since reloading the
/// error page would only show it again (see `error_page::retry_address`).
pub(in crate::shell) fn reload_page(browser: &Browser) {
    let frame = browser.main_frame();
    let shown = frame
        .as_ref()
        .map(|f| CefString::from(&f.url()).to_string())
        .unwrap_or_default();
    let address =
        tab_of(browser).and_then(|t| with_shell(|s| s.entries.get(&t).map(|e| e.url.clone())));
    match (
        frame,
        address
            .as_deref()
            .and_then(|a| error_page::retry_address(&shown, a)),
    ) {
        (Some(frame), Some(url)) => frame.load_url(Some(&CefString::from(url))),
        _ => browser.reload(),
    }
}

/// Moves the keyboard focus to the UI page's find bar.
pub(super) fn focus_find(w: WindowId) -> Result<(), String> {
    let (view, subscriber) =
        with_shell(|s| (s.win(w).ui_view.clone(), s.win(w).subscriber.clone()));
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
    if let Some(subscriber) = subscriber {
        send(&subscriber, r#"{"type":"focus-find"}"#);
    }
    Ok(())
}

/// Searches the active tab for `text`; empty text ends the search.
pub(super) fn find(w: WindowId, text: String, forward: bool, next: bool) -> Result<(), String> {
    if text.is_empty() {
        return stop_find(w);
    }
    with_active_browser(w, |b| {
        if let Some(host) = b.host() {
            let text = CefString::from(text.as_str());
            // CEF's `findNext` makes a match active: a request without it only counts
            // the matches, and the find bar said "0/3". With the same text it moves on,
            // so a new search first ends the one before, keeping its active match as the
            // place to start from (typing more of a word keeps the same match).
            if !next {
                host.stop_finding(0);
            }
            host.find(Some(&text), i32::from(forward), 0, 1);
        }
    });
    let started = with_shell(|s| {
        let active = s.win(w).tabs.active()?;
        (s.win(w).searching != Some(active)).then(|| {
            s.win_mut(w).searching = Some(active);
            active
        })
    });
    if let Some(tab) = started {
        emit(EventKind::FindStarted, || Event::FindStarted { tab });
    }
    Ok(())
}

/// Ends the search in the active tab.
pub(super) fn stop_find(w: WindowId) -> Result<(), String> {
    with_active_browser(w, |b| {
        if let Some(host) = b.host() {
            host.stop_finding(1);
        }
    });
    with_shell(|s| s.win_mut(w).find = None);
    push_state();
    end_search(w);
    Ok(())
}

/// Zooms the active tab one step in (`Some(true)`) or out (`Some(false)`), or back to
/// 100 % (`None`).
pub(super) fn zoom_active_tab(w: WindowId, step: Option<bool>) -> Result<(), String> {
    let target = with_shell(|s| {
        let entry = s.entries.get_mut(&s.win(w).tabs.active()?)?;
        let level = match step {
            Some(zoom_in) => zoom::step(entry.zoom, zoom_in)?,
            None => 0.0,
        };
        entry.zoom = level;
        Some((entry.browser.clone()?, level))
    });
    if let Some((browser, level)) = target {
        if let Some(host) = browser.host() {
            host.set_zoom_level(level);
        }
        push_state();
        if let Some(tab) = tab_of(&browser) {
            emit(EventKind::NavigationZoomChanged, || {
                Event::NavigationZoomChanged {
                    tab,
                    // Bounded by the largest zoom step (500 %).
                    percent: zoom::percent(level).round() as u32,
                }
            });
        }
    }
    Ok(())
}

/// Suggests open tabs and history for address-bar `input`, then asks the search engine.
pub(super) fn update_suggestions(w: WindowId, input: String) -> Result<(), String> {
    // A plugin's keyword or prefix mode: only that plugin gets the text, and the search
    // engine is not asked (the empty input supersedes a pending request).
    #[cfg(target_os = "linux")]
    {
        let hidden = with_shell(|s| super::super::plugin_omnibox::typing_is_hidden(s, w));
        if super::super::plugin_omnibox::typed(w, &input, hidden) {
            with_shell(|s| s.suggestions.clear());
            ask_for_suggestions(w, "");
            push_state();
            return Ok(());
        }
    }
    with_shell(|s| {
        let open: Vec<(TabId, &str, &str)> = s
            .win(w)
            .tabs
            .ids()
            .iter()
            .filter_map(|id| {
                // Private pages are never suggested, not even as open tabs.
                s.entries
                    .get(id)
                    .filter(|e| records_history(s, e.session))
                    .map(|e| (*id, e.url.as_str(), e.title.as_str()))
            })
            .collect();
        let found = history::suggest(&s.history, &open, &input, MAX_SUGGESTIONS);
        s.suggestions = found
            .into_iter()
            .map(|f| UiSuggestion {
                kind: if f.tab.is_some() {
                    SuggestionKind::Tab
                } else {
                    SuggestionKind::History
                },
                url: f.url,
                title: f.title,
                tab: f.tab,
                detail: None,
                from: None,
                icon: None,
            })
            .collect();
    });
    ask_for_suggestions(w, &input);
    push_state();
    Ok(())
}

/// Most pages one history list sends; the sheet asks again with words to find older ones.
const MAX_HISTORY_LISTED: usize = 200;

/// This session's history as the history sheet shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiHistory<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"history\""))]
    kind: &'static str,
    /// The words the list was asked for, so that an answer to an older question is
    /// told apart.
    query: &'a str,
    visits: Vec<UiVisit>,
    /// More pages matched than were sent.
    more: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiVisit {
    url: String,
    title: String,
    /// Seconds since the Unix epoch.
    #[cfg_attr(test, ts(type = "number"))]
    at: i64,
}

/// Sends the UI page of window `w` the history matching `query`.
pub(super) fn list_history(w: WindowId, query: &str) -> Result<(), String> {
    let (visits, more) = with_shell(|s| {
        let found = history::search(&s.history, query);
        let more = found.len() > MAX_HISTORY_LISTED;
        let visits = found
            .into_iter()
            .take(MAX_HISTORY_LISTED)
            .map(|v| UiVisit {
                url: v.url.clone(),
                title: v.title.clone(),
                at: v.at,
            })
            .collect();
        (visits, more)
    });
    send_to_ui(
        w,
        &UiHistory {
            kind: "history",
            query,
            visits,
            more,
        },
    );
    Ok(())
}

/// Forgets the visit to `url`; the history sheet asks for its list again.
pub(super) fn forget_visit(url: &str) -> Result<(), String> {
    with_shell(|s| history::forget(&mut s.history, url));
    Ok(())
}

/// Forgets the session's whole history; the history sheet asks for its list again.
pub(super) fn clear_history() -> Result<(), String> {
    with_shell(|s| s.history.clear());
    Ok(())
}

/// Opens the default search engine's start page in the active tab.
pub(super) fn go_home(w: WindowId) -> Result<(), String> {
    with_shell(|s| match s.search {
        EngineId::Builtin(engine) => Ok(engine.home_url().to_string()),
        EngineId::Custom(_) => {
            let engine = default_engine(s);
            Template::parse(engine.search_url)
                .map(|t| format!("{}/", t.origin()))
                .map_err(|e| {
                    format!(
                        "cannot open the start page of {}: the search URL {e}",
                        engine.name
                    )
                })
        }
    })
    .map(|home| load_in_active_tab(w, &home))
}

/// Chooses row `index` of the list in window `w`, a plugin's (keyword or prefix mode,
/// or live input): the plugin runs its command, or its `https` address opens in the
/// active tab.
#[cfg(target_os = "linux")]
pub(super) fn choose_suggestion(w: WindowId, index: usize) -> Result<(), String> {
    // The active tab may have become a private or protected one since the input was
    // typed.
    if with_shell(|s| super::super::plugin_omnibox::typing_is_hidden(s, w)) {
        super::super::plugin_omnibox::end(w);
        return Err(
            "plugin suggestions are not used in private tabs or protected containers".to_string(),
        );
    }
    if let Some(url) = super::super::plugin_omnibox::choose(w, index)? {
        load_in_active_tab(w, &url);
    }
    Ok(())
}

/// Loads `url` in the active tab and gives the page the keyboard focus.
fn load_in_active_tab(w: WindowId, url: &str) {
    // A tab whose session is still opening loads the address once it can.
    let waiting = with_shell(|s| {
        let entry = s
            .win(w)
            .tabs
            .active()
            .and_then(|id| s.entries.get_mut(&id))?;
        let awaiting = entry.awaiting.as_mut()?;
        *awaiting = url.to_string();
        entry.url = url.to_string();
        Some(())
    });
    if waiting.is_some() {
        push_state();
        return;
    }
    with_active_browser(w, |b| {
        if let Some(frame) = b.main_frame() {
            frame.load_url(Some(&CefString::from(url)));
        }
    });
    focus_active_tab(w);
}
