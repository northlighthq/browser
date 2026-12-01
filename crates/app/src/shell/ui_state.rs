//! Address-bar suggestions, bound actions and the state pushed to the UI page.

use super::*;

/// The default search engine. Settings are sanitized when loaded and removing the
/// default engine resets it, so the lookup fails only on a bug; that is reported and
/// the built-in default is used.
pub(super) fn default_engine(s: &Shell) -> search::Engine<'_> {
    search::engine(s.search, &s.custom_engines).unwrap_or_else(|| {
        eprintln!(
            "error: the default search engine {:?} is missing; searching with {}",
            s.search,
            SearchEngine::default().name()
        );
        search::builtin(SearchEngine::default())
    })
}

/// Whether the active tab belongs to a private session, where nothing typed is ever
/// sent for remote suggestions. Checked before every remote suggestion request (see
/// `ask_for_suggestions`); with no active tab, input is treated as private.
pub(super) fn active_tab_is_private(s: &Shell) -> bool {
    s.tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .is_none_or(|e| e.session.private_id().is_some())
}

/// Supersedes any remote suggestion request and, when remote suggestions are on and
/// `input` may be sent (`suggest::request`), schedules a request for it after the
/// debounce delay.
pub(super) fn ask_for_suggestions(input: &str) {
    let (superseded, scheduled) = with_shell(|s| {
        s.suggest_generation += 1;
        let superseded = s.suggest_pending.take().and_then(|p| p.request);
        if !s.remote_suggestions {
            return (superseded, None);
        }
        let private = active_tab_is_private(s);
        let Some(ask) = suggest::request(input, private, default_engine(s), &s.custom_engines)
        else {
            return (superseded, None);
        };
        let pending = PendingSuggest {
            generation: s.suggest_generation,
            url: ask.url,
            query: ask.query.to_string(),
            search_url: ask.search_url.to_string(),
            request: None,
        };
        s.suggest_pending = Some(pending);
        (superseded, Some(s.suggest_generation))
    });
    // Cancelled outside the borrow: cancelling completes the request at once.
    if let Some(request) = superseded {
        request.cancel();
    }
    if let Some(generation) = scheduled {
        let mut task = SuggestTask::new(generation, false);
        if post_delayed_task(ThreadId::UI, Some(&mut task), suggest::DEBOUNCE_MS) != 1 {
            eprintln!("error: cannot schedule a search suggestion request");
        }
    }
}

/// Sends the request for `generation` once the debounce delay is over, unless newer
/// input superseded it.
pub(super) fn send_suggestion_request(generation: u64) {
    let url = with_shell(|s| {
        s.suggest_pending
            .as_ref()
            .filter(|p| p.generation == generation && p.request.is_none())
            .map(|p| p.url.clone())
    });
    let Some(url) = url else { return };
    match suggest::fetch(&url, generation, suggestions_arrived) {
        Ok(request) => {
            let finished = with_shell(|s| match s.suggest_pending.as_mut() {
                Some(p) if p.generation == generation => {
                    p.request = Some(request);
                    None
                }
                _ => Some(request),
            });
            // Already answered or superseded while starting.
            if let Some(request) = finished {
                request.cancel();
                return;
            }
            let mut task = SuggestTask::new(generation, true);
            if post_delayed_task(ThreadId::UI, Some(&mut task), suggest::TIMEOUT_MS) != 1 {
                eprintln!("error: cannot schedule the search suggestion timeout");
            }
        }
        Err(e) => {
            with_shell(|s| s.suggest_pending = None);
            eprintln!("warning: no search suggestions: {e}");
        }
    }
}

/// Gives up the request for `generation` if it is still running.
pub(super) fn suggestion_timeout(generation: u64) {
    let request = with_shell(|s| {
        if s.suggest_pending
            .as_ref()
            .is_some_and(|p| p.generation == generation)
        {
            s.suggest_pending.take().and_then(|p| p.request)
        } else {
            None
        }
    });
    if let Some(request) = request {
        eprintln!(
            "warning: the search engine did not suggest anything within {} ms",
            suggest::TIMEOUT_MS
        );
        request.cancel();
    }
}

/// Shows the engine's suggestions after the local ones, if they answer the current input.
pub(super) fn suggestions_arrived(generation: u64, outcome: suggest::Outcome) {
    let pending = with_shell(|s| {
        if s.suggest_pending
            .as_ref()
            .is_some_and(|p| p.generation == generation)
        {
            s.suggest_pending.take()
        } else {
            None
        }
    });
    // Superseded, timed out or turned off: nobody waits for this answer.
    let Some(pending) = pending else { return };
    let found = outcome.and_then(|body| suggest::parse(&body, &pending.query));
    let template = Template::parse(&pending.search_url).map_err(|e| format!("the search URL {e}"));
    match found.and_then(|found| template.map(|t| (found, t))) {
        Ok((found, template)) => {
            with_shell(|s| {
                let room = MAX_ALL_SUGGESTIONS.saturating_sub(s.suggestions.len());
                s.suggestions
                    .extend(found.into_iter().take(room).map(|text| UiSuggestion {
                        kind: SuggestionKind::Search,
                        url: template.expand(&text),
                        title: text,
                        tab: None,
                    }));
            });
            push_state();
        }
        Err(e) => eprintln!("warning: no search suggestions: {e}"),
    }
}

wrap_task! {
    pub(super) struct SuggestTask {
        generation: u64,
        timeout: bool,
    }

    impl Task {
        fn execute(&self) {
            if self.timeout {
                suggestion_timeout(self.generation);
            } else {
                send_suggestion_request(self.generation);
            }
        }
    }
}

/// Runs a bindable action. The clipboard action needs the text a gesture supplies
/// (`Command::Gesture`) and is refused here.
pub(super) fn run_action(action: actions::Action) -> Result<(), String> {
    match (action, action.command()) {
        (_, Some(command)) => {
            run(command);
            Ok(())
        }
        (actions::Action::ToggleCompact, None) => {
            let compact = with_shell(|s| !s.compact);
            run(Command::SetCompact { compact });
            Ok(())
        }
        (actions::Action::NewContainerTab, None) => {
            perform_in_ui(MenuAction::ContainerPicker, None, None);
            Ok(())
        }
        (other, None) => Err(format!(
            "cannot run {other:?} without a gesture: it needs the clipboard"
        )),
    }
}

/// Opens the clipboard's text in a new tab if it is a web address (see
/// `omnibox::clipboard_url`), otherwise a blank tab with the address bar focused. The
/// text is never logged, not even in errors.
pub(super) fn open_tab_from_clipboard(clipboard: Option<&str>) -> Result<(), String> {
    match clipboard.and_then(omnibox::clipboard_url) {
        Some(url) => new_tab(&url, Open::Normal, None)
            .map_err(|_| "cannot open the clipboard's address in a new tab".to_string()),
        None => new_tab(NEW_TAB_URL, Open::Normal, None).map(|()| focus_address_bar()),
    }
}

/// Binds a recorded or chosen chord, or keeps the reason it was not bound for the
/// settings to show (which is not an error: the user is told there).
pub(super) fn bind_shortcut(
    action: actions::Action,
    chord: Chord,
    replace: bool,
) -> Result<(), String> {
    let bound = with_shell(|s| {
        s.recording = None;
        let result = s.keymap.bind(action, chord, replace);
        s.shortcut_notice = match &result {
            Ok(()) => None,
            Err(BindError::Conflict(other)) => Some(UiShortcutNotice {
                action,
                chord: chord.to_string(),
                conflict: Some(*other),
                reason: None,
            }),
            Err(BindError::Refused(why)) => Some(UiShortcutNotice {
                action,
                chord: chord.to_string(),
                conflict: None,
                reason: Some(why.clone()),
            }),
        };
        result.is_ok()
    });
    if bound {
        settings_changed(Setting::Shortcuts)
    } else {
        push_state();
        Ok(())
    }
}

pub(super) fn focus_active_tab() {
    let view = with_shell(|s| {
        let id = s.tabs.active()?;
        s.entries.get(&id).and_then(|e| e.view.clone())
    });
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
}

pub(super) fn focus_address_bar() {
    let (view, subscriber) = with_shell(|s| {
        let top_bar = s
            .top_bar
            .clone()
            .filter(|_| s.address_bar == AddressBar::Top);
        (top_bar.or_else(|| s.ui_view.clone()), s.subscriber.clone())
    });
    if let Some(view) = view {
        View::from(&view).request_focus();
    }
    if let Some(subscriber) = subscriber {
        send(&subscriber, r#"{"type":"focus-address-bar"}"#);
    }
}

/// Posts a command to run as its own UI-thread task.
pub(super) fn post(command: Command) {
    let mut task = CommandTask::new(command);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a browser command to the UI thread");
    }
}

pub(super) fn send(subscriber: &Arc<Mutex<dyn BrowserSideCallback>>, json: &str) {
    match subscriber.lock() {
        Ok(callback) => callback.success_str(json),
        Err(_) => eprintln!("error: UI subscription lock is poisoned"),
    }
}

pub(super) fn push_state() {
    let message = with_shell(|s| {
        let subscriber = s.subscriber.clone()?;
        let active = s.tabs.active();
        let current = active.and_then(|id| s.entries.get(&id));
        let state = UiState {
            kind: "state",
            tabs: s
                .tabs
                .ids()
                .iter()
                .filter_map(|id| {
                    s.entries.get(id).map(|e| UiTab {
                        id: *id,
                        title: &e.title,
                        url: &e.url,
                        loading: e.loading,
                        sleeping: e.frozen || e.discarded(),
                        pinned: e.pinned,
                        favicon: e.favicon.as_deref(),
                        audible: e.audible,
                        muted: e.muted,
                        waiting: s.prompts.iter().any(|p| p.tab == *id),
                        devtools: e.devtools.is_some(),
                        workspace: e.workspace,
                        group: e.group,
                        session: e.session,
                        bookmarked: bookmarks::contains(&s.bookmarks, &e.url),
                    })
                })
                .collect(),
            active,
            url: current.map_or("", |e| e.url.as_str()),
            loading: current.is_some_and(|e| e.loading),
            can_go_back: current.is_some_and(|e| e.can_go_back),
            can_go_forward: current.is_some_and(|e| e.can_go_forward),
            downloads: &s.downloads,
            find: s.find,
            // Bounded by the largest zoom step (500 %).
            zoom: current.map_or(100, |e| zoom::percent(e.zoom).round() as u32),
            status: &s.status,
            compact: s.compact,
            light: LIGHT_THEME.load(Ordering::Relaxed),
            suggestions: &s.suggestions,
            workspaces: s.spaces.workspaces(),
            groups: s.spaces.groups(),
            settings: UiSettings {
                search: s.search,
                custom_engines: &s.custom_engines,
                remote_suggestions: s.remote_suggestions,
                follow_system: s.follow_system,
                ad_blocking: s.ad_blocking,
                filters: &s.filters,
                download_dir: s
                    .download_dir
                    .as_deref()
                    .and_then(|d| d.to_str())
                    .unwrap_or(""),
                custom_download_dir: s.custom_download_dir.is_some(),
                memory_budget_mb: cfg!(target_os = "linux")
                    .then_some(s.policy.budget_bytes / (1024 * 1024)),
                address_bar: s.address_bar,
                sidebar_side: s.sidebar_side,
                dock_side: s.dock.side,
                accent: s.accent,
                density: s.density,
                corners: s.corners,
                glass: s.glass,
            },
            settings_open: s.settings_open,
            dock_open: s.dock.open,
            active_workspace: s.active_workspace,
            split: s.split,
            window_buttons: FRAMELESS,
            containers: s.containers.list(),
            notice: s.notice.as_deref(),
            shortcuts: actions::Action::ALL
                .into_iter()
                .filter(|a| a.bindable_to_keys())
                .map(|action| UiShortcut {
                    action,
                    chords: s
                        .keymap
                        .chords(action)
                        .iter()
                        .map(Chord::to_string)
                        .collect(),
                    customized: s.keymap.is_customized(action),
                })
                .collect(),
            gestures: Gesture::ALL
                .into_iter()
                .map(|gesture| UiGesture {
                    gesture,
                    action: s.gestures.action(gesture),
                    customized: s.gestures.is_customized(gesture),
                })
                .collect(),
            recording: s.recording,
            shortcut_notice: s.shortcut_notice.clone(),
            shield: {
                let site = current.and_then(|e| shield::site(&e.url));
                UiShield {
                    blocked: current
                        .and_then(|e| e.browser.as_ref())
                        .map_or(0, |b| shield::blocked(b.identifier())),
                    applies: site.is_some(),
                    allowed: site.is_some_and(|s| shield::is_site_allowed(&s)),
                }
            },
            menu: s.menu.as_ref().filter(|m| m.open).map(|m| UiMenu {
                token: m.token,
                items: &m.built.items,
                x: m.x,
                y: m.y,
                native: m.native,
                keep_focus: m.keep_focus,
                target: match &m.target {
                    MenuSubject::Ui { target, .. } => Some(target),
                    _ => None,
                },
                context: m.context,
            }),
            passwords: passwords::ui_state(s),
            card: s.card.as_ref().filter(|c| c.open).map(|c| UiCardRef {
                token: c.token,
                card: c.kind,
            }),
            prompt: s
                .prompts
                .iter()
                .find(|p| Some(p.tab) == active)
                .map(|p| UiPrompt {
                    id: p.id,
                    kind: p.kind,
                    origin: &p.origin,
                    message: &p.message,
                    default_text: &p.default_text,
                }),
        };
        match serde_json::to_string(&state) {
            Ok(json) => Some((subscriber, json)),
            Err(e) => {
                eprintln!("error: cannot serialize UI state: {e}");
                None
            }
        }
    });
    if let Some((subscriber, json)) = message {
        send(&subscriber, &json);
    }
}

/// Applies `f` to the tab entry owning `browser`, then refreshes the UI.
/// Returns whether that tab is the active one, or `None` if no tab owns `browser`.
pub(super) fn update_tab(
    browser: Option<&mut Browser>,
    f: impl FnOnce(&mut TabEntry),
) -> Option<bool> {
    let browser_id = browser.map(|b| b.identifier())?;
    let is_active = with_shell(|s| {
        let (&id, entry) = s.entries.iter_mut().find(|(_, e)| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        })?;
        f(entry);
        Some(s.tabs.active() == Some(id))
    })?;
    push_state();
    Some(is_active)
}

pub(super) fn is_ui_browser(browser: &Browser) -> bool {
    with_shell(|s| {
        s.ui_browser
            .as_ref()
            .is_some_and(|b| b.identifier() == browser.identifier())
    })
}
