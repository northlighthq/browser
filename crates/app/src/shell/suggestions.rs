//! Address-bar suggestions: open tabs and history first, then, when enabled and the input
//! may be sent (see `suggest`), the search engine's suggestions.
//!
//! Remote requests are debounced, and each input gets a generation number: an answer for
//! older input is dropped. Nothing typed in a private tab is ever sent.

use super::*;

/// Most address-bar suggestions from open tabs and history shown at once.
pub(super) const MAX_SUGGESTIONS: usize = 8;

/// Most address-bar suggestions shown at once, including the search engine's: room for
/// the engine's full answer (`suggest::MAX_SUGGESTIONS`) after a few local ones.
const MAX_ALL_SUGGESTIONS: usize = 10;

/// A remote suggestion request (see `suggest`): debounced, then running.
pub(super) struct PendingSuggest {
    /// The `suggest_generation` it belongs to.
    generation: u64,
    /// The suggestion endpoint URL with the query in it.
    url: String,
    /// The query sent, and the engine's search template that suggestions open.
    query: String,
    search_url: String,
    /// `None` until the debounce delay is over.
    pub(super) request: Option<Urlrequest>,
}

/// An address-bar suggestion; `tab` is set when the page is already open there.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiSuggestion {
    pub(super) kind: SuggestionKind,
    /// The page to open. For a search suggestion, the engine's search URL for it, so
    /// that choosing what an engine suggested always searches and never opens an
    /// address the engine chose.
    pub(super) url: String,
    /// The page title, or the suggested query.
    pub(super) title: String,
    pub(super) tab: Option<TabId>,
    /// A plugin's second line for its row.
    pub(super) detail: Option<String>,
    /// The name of the plugin a row comes from.
    pub(super) from: Option<String>,
    /// A plugin row's own icon: a PNG `data:` URL re-encoded by the browser process
    /// from the plugin's package.
    pub(super) icon: Option<String>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum SuggestionKind {
    /// An open tab.
    Tab,
    /// A page visited in this session.
    History,
    /// A query suggested by the search engine.
    Search,
    /// A row a plugin suggested, in its keyword or prefix mode or for live input; `url`
    /// is empty when choosing it runs the plugin's command.
    Plugin,
}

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
pub(super) fn active_tab_is_private(s: &Shell, w: WindowId) -> bool {
    s.win(w)
        .tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .is_none_or(|e| e.session.private_id().is_some())
}

/// Supersedes any remote suggestion request and, when remote suggestions are on and
/// `input` may be sent (`suggest::request`), schedules a request for it after the
/// debounce delay.
pub(super) fn ask_for_suggestions(w: WindowId, input: &str) {
    let (superseded, scheduled) = with_shell(|s| {
        s.suggest_generation += 1;
        let superseded = s.suggest_pending.take().and_then(|p| p.request);
        if !s.remote_suggestions {
            return (superseded, None);
        }
        let private = active_tab_is_private(s, w);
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
fn send_suggestion_request(generation: u64) {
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
fn suggestion_timeout(generation: u64) {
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
fn suggestions_arrived(generation: u64, outcome: suggest::Outcome) {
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
                        detail: None,
                        from: None,
                        icon: None,
                    }));
            });
            push_state();
        }
        Err(e) => eprintln!("warning: no search suggestions: {e}"),
    }
}

/// Where a new tab page's suggestion answer goes: the body its resource handler serves
/// (`shell/handlers/request.rs`), and the callback that lets it continue.
#[derive(Clone)]
pub(super) struct NewTabReply {
    pub(super) body: Arc<Mutex<Option<Vec<u8>>>>,
    pub(super) callback: Callback,
}

impl NewTabReply {
    /// Answers with `found` as a JSON array of strings (empty: nothing to suggest).
    fn send(&self, found: &[String]) {
        let json = match serde_json::to_vec(found) {
            Ok(json) => json,
            Err(e) => {
                eprintln!("error: cannot encode search suggestions: {e}");
                b"[]".to_vec()
            }
        };
        match self.body.lock() {
            Ok(mut body) => *body = Some(json),
            Err(_) => eprintln!("error: the new tab page's suggestion answer is unusable"),
        }
        self.callback.cont();
    }
}

/// A new tab page's remote suggestion request, running.
pub(super) struct NewTabSuggest {
    reply: NewTabReply,
    query: String,
    request: Option<Urlrequest>,
}

/// Answers the search box of the new tab page in the tab of `browser_id` about `input`,
/// with the engine's suggestions under the address bar's rules: only when remote
/// suggestions are on, only for a tab that still shows the new tab page, never from a
/// private session, and only input `suggest::request` lets go. Anything else gets an
/// empty answer at once. The page debounces and supersedes its own requests.
pub(super) fn answer_new_tab(browser_id: i32, input: &str, reply: NewTabReply) {
    let started = with_shell(|s| {
        if !s.remote_suggestions {
            return None;
        }
        let entry = s.entries.values().find(|e| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        })?;
        if entry.url != NEW_TAB_URL {
            return None;
        }
        let private = entry.session.private_id().is_some();
        let ask = suggest::request(input, private, default_engine(s), &s.custom_engines)?;
        let (url, query) = (ask.url, ask.query.to_string());
        s.new_tab_suggest_generation += 1;
        let generation = s.new_tab_suggest_generation;
        s.new_tab_suggest.insert(
            generation,
            NewTabSuggest {
                reply: reply.clone(),
                query,
                request: None,
            },
        );
        Some((generation, url))
    });
    let Some((generation, url)) = started else {
        reply.send(&[]);
        return;
    };
    match suggest::fetch(&url, generation, new_tab_suggestions_arrived) {
        Ok(request) => {
            // Answered while starting: the request is done.
            let running = with_shell(|s| match s.new_tab_suggest.get_mut(&generation) {
                Some(p) => {
                    p.request = Some(request);
                    true
                }
                None => false,
            });
            if running {
                let mut task = NewTabSuggestTimeout::new(generation);
                if post_delayed_task(ThreadId::UI, Some(&mut task), suggest::TIMEOUT_MS) != 1 {
                    eprintln!("error: cannot schedule the new tab page's suggestion timeout");
                }
            }
        }
        Err(e) => {
            with_shell(|s| s.new_tab_suggest.remove(&generation));
            eprintln!("warning: no search suggestions for the new tab page: {e}");
            reply.send(&[]);
        }
    }
}

/// Hands the engine's answer to the new tab page that asked for it.
fn new_tab_suggestions_arrived(generation: u64, outcome: suggest::Outcome) {
    let Some(pending) = with_shell(|s| s.new_tab_suggest.remove(&generation)) else {
        return;
    };
    match outcome.and_then(|body| suggest::parse(&body, &pending.query)) {
        Ok(found) => pending.reply.send(&found),
        Err(e) => {
            eprintln!("warning: no search suggestions for the new tab page: {e}");
            pending.reply.send(&[]);
        }
    }
}

wrap_task! {
    struct NewTabSuggestTimeout {
        generation: u64,
    }

    impl Task {
        fn execute(&self) {
            let pending = with_shell(|s| s.new_tab_suggest.remove(&self.generation));
            if let Some(pending) = pending {
                if let Some(request) = pending.request {
                    request.cancel();
                }
                pending.reply.send(&[]);
            }
        }
    }
}

// Starts `answer_new_tab` on the UI thread, where the shell's state lives; the new tab
// page's resource handler asks from the IO thread.
wrap_task! {
    pub(super) struct NewTabSuggestTask {
        browser_id: i32,
        input: String,
        reply: NewTabReply,
    }

    impl Task {
        fn execute(&self) {
            answer_new_tab(self.browser_id, &self.input, self.reply.clone());
        }
    }
}

wrap_task! {
    struct SuggestTask {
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
