//! Search's sources card (ADR 0068): a panel beside DuckDuckGo's results page that the
//! browser fills with what other sources (`metasearch::card`) answer to the same query.
//!
//! The card is the browser's own: a window the UI page opens and draws into, like the
//! dock's parts, laid out after the pages in the page area. Nothing of it is in
//! DuckDuckGo's page, and nothing is read out of that page: the query is the one the
//! address bar searched for. Each source is asked once per search from the address
//! bar, through the browser's cookie-less requests (`navigation::fetch`), never in
//! private tabs, never before the search and never for DuckDuckGo's own next page.

use super::*;
use metasearch::card::{self, CardSource, Item};
use serde_json::json;
use std::collections::BTreeMap;

/// Window name the UI page gives the card (`window.open`); see `on_before_popup`.
pub(in crate::shell) const SEARCH_CARD_NAME: &str = "browser-search-card";

/// The card's width in DIP.
const CARD_WIDTH: i32 = 320;

/// Largest answer read from a source; the card shows three items of each.
const MAX_ANSWER_BYTES: usize = 256 * 1024;

/// What one source of a card shows.
#[derive(Serialize, Clone)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Status {
    Loading,
    Done { items: Vec<Item> },
    Failed { why: String },
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SourceView {
    id: CardSource,
    name: &'static str,
    credit: &'static str,
    #[serde(flatten)]
    status: Status,
}

/// A tab's card: the search it answers and what each source answered so far.
struct Card {
    query: String,
    /// Tells this search's answers from an earlier one's.
    number: u64,
    /// Changes with every answer, so the interface gets each state once.
    revision: u32,
    /// The tab shows Search's results (or is loading them): the card is shown.
    shown: bool,
    sources: Vec<SourceView>,
    requests: Vec<Urlrequest>,
}

/// A card as sent to a window's interface: its tab, search number and revision; `None`
/// for no card.
type Sent = Option<(TabId, u64, u32)>;

thread_local! {
    static CARDS: RefCell<BTreeMap<TabId, Card>> = const { RefCell::new(BTreeMap::new()) };
    static NUMBERS: Cell<u64> = const { Cell::new(0) };
    /// What each window's interface was last sent.
    static SENT: RefCell<BTreeMap<WindowId, Sent>> = const { RefCell::new(BTreeMap::new()) };
}

/// Asks window `w`'s UI page to open the card, once, while the search engine is Search,
/// so that it is in place before the first search (as `ensure_surface` does for menus).
pub(super) fn ensure(w: WindowId) {
    let (ui, needed) = with_shell(|s| {
        let win = s.win(w);
        let needed = s.search == EngineId::Builtin(SearchEngine::Search)
            && win.search_card.is_none()
            && win.search_card_browser.is_none()
            && win.search_card_request.is_none();
        (win.ui_browser.clone(), needed)
    });
    let Some(ui) = ui.filter(|_| needed) else {
        return;
    };
    match evaluate_as_gesture(&ui, "openSearchCard()") {
        Ok(id) => with_shell(|s| s.win_mut(w).search_card_request = Some(id)),
        Err(e) => {
            eprintln!("warning: cannot ask the browser UI to open Search's sources card: {e}")
        }
    }
}

/// [`ensure`] for every window, after the search engine changed.
pub(super) fn ensure_everywhere() {
    for w in with_shell(|s| s.windows.keys().copied().collect::<Vec<_>>()) {
        ensure(w);
    }
}

/// Puts the card the UI page opened after the pages of window `w`'s page area, hidden
/// until a tab shows Search's results.
pub(in crate::shell) fn adopt(w: WindowId, popup: &BrowserView) -> Result<(), String> {
    let content = with_shell(|s| s.win(w).content.clone()).ok_or("the page area is not ready")?;
    let mut view = View::from(popup);
    view.set_visible(0);
    // Its box layout gives it no flex: the card keeps its width and the pages share the
    // rest (see `layout_pages`).
    content.add_child_view(Some(&mut view));
    with_shell(|s| s.win_mut(w).search_card = Some(popup.clone()));
    refresh(w);
    Ok(())
}

/// The language whose Wikipedia and Wikidata labels the card asks for: the user's
/// locale (POSIX precedence for messages).
fn language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

/// Window `w`'s active tab `tab` is about to load Search's results page `url` from the
/// address bar: asks each source about its query and shows the card with a skeleton per
/// source. Private tabs get no card: nothing typed there goes anywhere but the search.
pub(super) fn start(w: WindowId, tab: TabId, url: &str) {
    let Some(query) = crate::navigation::search_skin::query_of(url) else {
        return;
    };
    let private = with_shell(|s| {
        s.entries
            .get(&tab)
            .is_none_or(|e| matches!(e.session, Session::Private { .. }))
    });
    let old = CARDS.with(|c| c.borrow_mut().remove(&tab));
    // Cancelled outside the borrow: a cancel can complete the request at once.
    cancel(old);
    if private {
        refresh(w);
        return;
    }
    let number = NUMBERS.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let sources = CardSource::ALL
        .iter()
        .map(|&id| SourceView {
            id,
            name: id.name(),
            credit: id.credit(),
            status: Status::Loading,
        })
        .collect();
    CARDS.with(|c| {
        c.borrow_mut().insert(
            tab,
            Card {
                query: query.clone(),
                number,
                revision: 0,
                shown: true,
                sources,
                requests: Vec::new(),
            },
        )
    });
    let language = language();
    for source in CardSource::ALL {
        let request = card::request(source, &query, &language);
        let asked = request.url.clone();
        let done = Box::new(move |outcome| answered(tab, number, source, &asked, outcome));
        match crate::navigation::fetch::get(&request.url, request.accept, MAX_ANSWER_BYTES, done) {
            Ok(started) => {
                let kept = CARDS.with(|c| {
                    c.borrow_mut()
                        .get_mut(&tab)
                        .filter(|card| card.number == number)
                        .map(|card| card.requests.push(started.clone()))
                        .is_some()
                });
                if !kept {
                    started.cancel();
                }
            }
            Err(e) => {
                eprintln!(
                    "warning: Search's sources card cannot ask {}: {e}",
                    source.name()
                );
                set_status(
                    tab,
                    number,
                    source,
                    Status::Failed {
                        why: "the browser could not ask it".to_string(),
                    },
                );
            }
        }
    }
    refresh(w);
}

fn cancel(card: Option<Card>) {
    for request in card.into_iter().flat_map(|c| c.requests) {
        request.cancel();
    }
}

/// Source `source` answered search `number` of tab `tab` (asked at `asked`).
fn answered(
    tab: TabId,
    number: u64,
    source: CardSource,
    asked: &str,
    outcome: crate::navigation::fetch::Outcome,
) {
    let status = match outcome {
        Ok(body) => match card::answer(source, asked, &body) {
            Ok(items) => Status::Done { items },
            Err(failure) => {
                eprintln!(
                    "warning: Search's sources card: {} {failure}",
                    source.name()
                );
                Status::Failed {
                    why: match failure {
                        metasearch::source::Failure::Status(code) => {
                            card::status_text(source, code)
                        }
                        metasearch::source::Failure::Blocked(why) => why,
                        metasearch::source::Failure::Unreadable(_) => {
                            "its answer could not be read".to_string()
                        }
                    },
                }
            }
        },
        // A later search replaced this one.
        Err(e) if e == "cancelled" => return,
        Err(e) => Status::Failed {
            why: fetch_failure(source, &e),
        },
    };
    set_status(tab, number, source, status);
    if let Some(w) = with_shell(|s| s.window_of_tab(tab)) {
        refresh(w);
    }
}

/// Words for the card from a failed request's error (`navigation::fetch`).
fn fetch_failure(source: CardSource, error: &str) -> String {
    match error
        .strip_prefix("the server answered with HTTP status ")
        .and_then(|code| code.parse().ok())
    {
        Some(code) => card::status_text(source, code),
        None if error.starts_with("the answer is larger than") => {
            "its answer was too large".to_string()
        }
        None => "it could not be reached".to_string(),
    }
}

fn set_status(tab: TabId, number: u64, source: CardSource, status: Status) {
    CARDS.with(|c| {
        if let Some(card) = c
            .borrow_mut()
            .get_mut(&tab)
            .filter(|card| card.number == number)
            && let Some(view) = card.sources.iter_mut().find(|v| v.id == source)
        {
            view.status = status;
            card.revision += 1;
        }
    });
}

/// Tab `tab` now shows a page that is (`results`) or is not one of Search's results
/// pages: its card shows with the results and hides with any other page.
pub(super) fn page_changed(tab: TabId, results: bool) {
    let changed = CARDS.with(|c| {
        c.borrow_mut()
            .get_mut(&tab)
            .filter(|card| card.shown != results)
            .map(|card| {
                card.shown = results;
                card.revision += 1;
            })
            .is_some()
    });
    if changed && let Some(w) = with_shell(|s| s.window_of_tab(tab)) {
        refresh(w);
    }
}

/// Forgets the cards of tabs that closed.
pub(super) fn forget_closed() {
    let gone: Vec<Card> = CARDS.with(|c| {
        let mut cards = c.borrow_mut();
        let closed: Vec<TabId> = with_shell(|s| {
            cards
                .keys()
                .filter(|tab| !s.entries.contains_key(tab))
                .copied()
                .collect()
        });
        closed.iter().filter_map(|tab| cards.remove(tab)).collect()
    });
    for card in gone {
        cancel(Some(card));
    }
}

/// The tab whose card window `w` shows now, if any: its active tab, while it has a card
/// it shows, outside split view and page fullscreen, once the card is in place.
fn wanted(w: WindowId) -> Option<TabId> {
    let tab = with_shell(|s| {
        let win = s.win(w);
        let ready = win.search_card.is_some() && win.split.is_none() && win.fullscreen.is_none();
        win.tabs.active().filter(|_| ready)
    })?;
    CARDS.with(|c| {
        c.borrow()
            .get(&tab)
            .is_some_and(|card| card.shown)
            .then_some(tab)
    })
}

/// Shows or hides window `w`'s card for its active tab; `true` when that changed, and
/// the pages need laying out again. Called by `layout_pages`, so split view and page
/// fullscreen hide it.
pub(super) fn fit(w: WindowId) -> bool {
    let Some(view) = with_shell(|s| s.win(w).search_card.clone()) else {
        return false;
    };
    let mut view = View::from(&view);
    let want = wanted(w).is_some();
    if (view.is_visible() == 1) == want {
        return false;
    }
    if want && let Some(content) = with_shell(|s| s.win(w).content.clone()) {
        // After the pages, whichever were added since.
        content.reorder_child_view(Some(&mut view), -1);
    }
    view.set_visible(i32::from(want));
    true
}

/// Sends window `w`'s interface the card it shows now (or none) if that changed, then
/// shows or hides the card.
pub(super) fn refresh(w: WindowId) {
    let tab = wanted(w);
    let message =
        tab.and_then(|tab| {
            CARDS.with(|c| {
            let cards = c.borrow();
            let card = cards.get(&tab)?;
            Some(((tab, card.number, card.revision), json!({
                "type": "search_card",
                "card": { "number": card.number, "query": card.query, "sources": card.sources },
            })))
        })
        });
    let key = message.as_ref().map(|(key, _)| *key);
    let changed = SENT.with(|sent| sent.borrow_mut().insert(w, key) != Some(key));
    if changed && let Some(subscriber) = with_shell(|s| s.win(w).subscriber.clone()) {
        let body = message
            .map(|(_, m)| m)
            .unwrap_or_else(|| json!({ "type": "search_card", "card": null }));
        send(&subscriber, &body.to_string());
    }
    if fit(w) {
        layout_pages(w);
    }
}

// The card: a popup of the UI page (see `adopt`).
wrap_browser_view_delegate! {
    pub(in crate::shell) struct SearchCardViewDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            // The page area's box layout stretches it to the pages' height.
            Size { width: CARD_WIDTH, height: CARD_WIDTH }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// The card's client. Like the top bar it runs no script of its own, has no bridge,
// shows only its blank page and opens nothing: its links go through the UI page's
// commands, which check them.
wrap_client! {
    pub struct SearchCardClient {
        window: WindowId,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SearchCardLifeSpanHandler::new(self.window))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(TopBarRequestHandler::new())
        }

        // Shortcuts work while the card has the focus.
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ShortcutHandler::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(UiContextMenuHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct SearchCardLifeSpanHandler {
        window: WindowId,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let w = self.window;
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
            let browser = browser.cloned();
            with_shell(|s| s.win_mut(w).search_card_browser = browser);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // It leaves the page area, never closing the window, in a task of its own
            // as for the top bar (`DetachTopBarTask`).
            let mut task = DetachSearchCardTask::new(self.window);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule closing Search's sources card");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            let w = self.window;
            with_shell(|s| s.win_mut(w).search_card_browser = None);
            browser_closed();
        }
    }
}

wrap_task! {
    struct DetachSearchCardTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let Some(view) = with_window(self.window, |win| win.search_card.take()).flatten() else {
                return;
            };
            let mut view = View::from(&view);
            match view.parent_view().and_then(|p| p.as_panel()) {
                Some(parent) => parent.remove_child_view(Some(&mut view)),
                None => eprintln!("error: Search's sources card has no panel to leave"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_requests_read_as_words() {
        assert_eq!(
            fetch_failure(
                CardSource::GitHub,
                "the server answered with HTTP status 403"
            ),
            card::status_text(CardSource::GitHub, 403)
        );
        assert_eq!(
            fetch_failure(
                CardSource::Wikidata,
                "the answer is larger than 262144 bytes"
            ),
            "its answer was too large"
        );
        assert_eq!(
            fetch_failure(CardSource::Wikidata, "network error -105"),
            "it could not be reached"
        );
        assert_eq!(
            fetch_failure(
                CardSource::Wikidata,
                "the server answered with HTTP status x"
            ),
            "it could not be reached"
        );
    }
}
