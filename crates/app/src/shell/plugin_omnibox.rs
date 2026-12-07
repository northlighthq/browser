//! Plugins' address-bar keyword and prefix modes (`omnibox.keyword`,
//! `navigation::keyword`).
//!
//! When what the user typed is a granted plugin's keyword, a space and more, or starts
//! with its prefix character, the text after them goes to that plugin only
//! (`omnibox_input`, numbered, mode `keyword` or `prefix`), the browser asks no search
//! engine for it, and the plugin's answer (`omnibox_suggestions`, at most six rows)
//! replaces the list, attributed to it. An answer to older input is dropped. Choosing a
//! row runs the plugin's command with the row's key, with no page data, or opens the
//! row's `https` address. Nothing typed in a private tab or a protected container's tab
//! enters either mode, and anything typed outside them never reaches a plugin.

use super::*;
use crate::navigation::keyword;
use ipc::delivery::OmniboxMode;
use ipc::request::SuggestionRow;
use std::collections::BTreeSet;

/// Most rows of a plugin's answer shown (widgets, section 3.4).
const MAX_ROWS: usize = 6;

/// The address bar in a plugin's keyword or prefix mode.
struct Mode {
    window: WindowId,
    plugin: String,
    /// The plugin's name, for the field's chip and the rows' attribution.
    name: String,
    /// The number of the input last sent to the plugin.
    input: u32,
    /// The rows of its answer to that input, as shown.
    rows: Vec<SuggestionRow>,
}

thread_local! {
    static MODE: RefCell<Option<Mode>> = const { RefCell::new(None) };
    static NEXT_INPUT: Cell<u32> = const { Cell::new(0) };
    /// Plugins already told that their keyword or prefix is taken, with it.
    static TAKEN_TOLD: RefCell<BTreeSet<(String, String)>> = const { RefCell::new(BTreeSet::new()) };
    /// Plugins already told that their rows' package icons are not shown.
    static ICON_TOLD: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// The keywords and prefixes in use, those of plugins holding `omnibox.keyword` (a
/// keyword a search engine of the user has is left out), and the user's search engine
/// keywords. A plugin that loses its keyword or prefix is told once, in the log and with
/// a notice of its own.
fn assigned() -> (Vec<keyword::Keyword>, Vec<keyword::Keyword>, Vec<String>) {
    let plugins = plugin_hosts::keywords();
    let prefixes: Vec<(String, String)> = plugin_hosts::prefixes()
        .into_iter()
        .map(|(prefix, id)| (prefix.to_string(), id))
        .collect();
    let engines: Vec<String> = with_shell(|s| {
        s.custom_engines
            .iter()
            .filter_map(|e| e.keyword.clone())
            .collect()
    });
    let engine_refs: Vec<&str> = engines.iter().map(String::as_str).collect();
    let (keywords, taken_keywords) = keyword::assign(&as_refs(&plugins), &engine_refs);
    // An engine keyword never shadows a prefix: `keyword::route` gives input that
    // starts with an engine keyword and a space to the engine.
    let (prefixes, taken_prefixes) = keyword::assign(&as_refs(&prefixes), &[]);
    for (what, t) in taken_keywords
        .iter()
        .map(|t| ("keyword", t))
        .chain(taken_prefixes.iter().map(|t| ("prefix", t)))
    {
        let first = TAKEN_TOLD.with(|told| {
            told.borrow_mut()
                .insert((t.plugin.clone(), t.keyword.clone()))
        });
        if first {
            eprintln!(
                "warning: plugin {}: its address-bar {what} {:?} is taken by {}; typing it does not reach the plugin",
                t.plugin, t.keyword, t.by
            );
            plugin_hosts::notify(
                &t.plugin,
                &format!(
                    "Its address-bar {what} \"{}\" is taken by {}, so typing it does not reach this plugin.",
                    t.keyword,
                    if t.by == "a search engine" {
                        "one of your search engines".to_string()
                    } else {
                        plugin_hosts::plugin_name(&t.by).unwrap_or(t.by.clone())
                    }
                ),
                Vec::new(),
            );
        }
    }
    (keywords, prefixes, engines)
}

/// `list`'s pairs as `keyword::assign` takes them.
fn as_refs(list: &[(String, String)]) -> Vec<(&str, &str)> {
    list.iter()
        .map(|(k, id)| (k.as_str(), id.as_str()))
        .collect()
}

/// The plugin, text and mode `input` goes to in keyword or prefix mode
/// (`keyword::route`); `None` when it is no plugin's.
fn plugin_route(input: &str) -> Option<(String, String, OmniboxMode)> {
    let (keywords, prefixes, engines) = assigned();
    let engines: Vec<&str> = engines.iter().map(String::as_str).collect();
    match keyword::route(input, &keywords, &prefixes, &engines) {
        keyword::Route::Plugin { plugin, text, mode } => {
            Some((plugin.to_string(), text.to_string(), mode))
        }
        keyword::Route::Engine | keyword::Route::Plain => None,
    }
}

/// Whether nothing typed in window `w` may reach a plugin: its active tab is private
/// or a protected container's, or there is none.
pub(super) fn typing_is_hidden(s: &Shell, w: WindowId) -> bool {
    s.win(w)
        .tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .is_none_or(|e| s.containers.plugin_scope(e.session) != Scope::Open)
}

/// Called with each address-bar input of window `w`. True when it is in a plugin's
/// keyword or prefix mode: the text after the keyword or prefix went to that plugin
/// (when it is text a message may carry), and the caller asks nobody else. False
/// otherwise, which ends the mode; always while typing is `hidden`
/// (`typing_is_hidden`).
pub(super) fn typed(w: WindowId, input: &str, hidden: bool) -> bool {
    let found = if hidden { None } else { plugin_route(input) };
    let Some((plugin, text, mode)) = found else {
        MODE.with(|m| m.borrow_mut().take());
        return false;
    };
    let input = NEXT_INPUT.with(|n| {
        let next = n.get().wrapping_add(1);
        n.set(next);
        next
    });
    let name = plugin_hosts::plugin_name(&plugin).unwrap_or_else(|| plugin.clone());
    MODE.with(|m| {
        *m.borrow_mut() = Some(Mode {
            window: w,
            plugin: plugin.clone(),
            name,
            input,
            rows: Vec::new(),
        })
    });
    match ipc::text::Text::new(&text) {
        Ok(text) => {
            if !plugin_hosts::omnibox_input(&plugin, input, text, mode) {
                eprintln!(
                    "warning: address-bar input for plugin {plugin} not sent: the plugin hosts stopped"
                );
            }
        }
        // Too long or with control characters: nothing is sent, and no row is shown.
        Err(e) => eprintln!("warning: address-bar input for plugin {plugin} not sent: {e}"),
    }
    true
}

/// Enter on address-bar input `input` in window `w`: `None` when it is not a plugin's
/// keyword or prefix input, and the caller opens or searches it. Otherwise the typed
/// text is never opened or searched: the plugin's first row is chosen (see `choose`),
/// or nothing happens while it has not answered. Always `None` while typing is `hidden`
/// (`typing_is_hidden`).
pub(super) fn enter(
    w: WindowId,
    input: &str,
    hidden: bool,
) -> Option<Result<Option<String>, String>> {
    if hidden || plugin_route(input).is_none() {
        return None;
    }
    let answered = MODE.with(|m| {
        m.borrow()
            .as_ref()
            .is_some_and(|mode| mode.window == w && !mode.rows.is_empty())
    });
    Some(if answered { choose(w, 0) } else { Ok(None) })
}

/// Ends window `w`'s keyword or prefix mode, if it is in one, and clears the plugin's rows.
pub(super) fn end(w: WindowId) {
    let ended = MODE.with(|m| {
        let mut m = m.borrow_mut();
        let ours = m.as_ref().is_some_and(|mode| mode.window == w);
        if ours {
            m.take();
        }
        ours
    });
    if ended {
        with_shell(|s| s.suggestions.clear());
        push_state();
    }
}

/// The name of the plugin whose keyword or prefix mode window `w`'s address bar is in.
pub(super) fn keyword_name(w: WindowId) -> Option<String> {
    MODE.with(|m| {
        m.borrow()
            .as_ref()
            .filter(|mode| mode.window == w)
            .map(|mode| mode.name.clone())
    })
}

/// `plugin`'s rows for its input `input`: shown, in place of the list, ordered by
/// score (`keyword::ordered`), when they answer the input last sent to it; dropped
/// otherwise.
pub(super) fn answer(plugin: &str, input: u32, rows: Vec<SuggestionRow>) {
    // No row shows its own icon yet; a package icon needs decoding first (ADR 0075),
    // which is not built. The plugin's author is told once.
    if rows.iter().any(|row| {
        row.icon
            .as_ref()
            .is_some_and(|i| i.package_path().is_some())
    }) && ICON_TOLD.with(|told| told.borrow_mut().insert(plugin.to_string()))
    {
        eprintln!(
            "warning: plugin {plugin}: this version does not show package icons in address-bar rows; its rows show the plugin's icon"
        );
    }
    let shown = MODE.with(|m| {
        let mut m = m.borrow_mut();
        let mode = m
            .as_mut()
            .filter(|mode| mode.plugin == plugin && mode.input == input)?;
        mode.rows = keyword::ordered(rows, MAX_ROWS);
        Some(
            mode.rows
                .iter()
                .map(|row| UiSuggestion {
                    kind: SuggestionKind::Plugin,
                    url: row
                        .url
                        .as_ref()
                        .map(|u| u.as_str().to_string())
                        .unwrap_or_default(),
                    title: row.title.as_str().to_string(),
                    tab: None,
                    detail: row.detail.as_ref().map(|d| d.as_str().to_string()),
                    from: Some(mode.name.clone()),
                })
                .collect::<Vec<_>>(),
        )
    });
    if let Some(suggestions) = shown {
        with_shell(|s| s.suggestions = suggestions);
        push_state();
    }
}

/// The user chose row `index` of the plugin's answer in window `w`: runs its command,
/// or returns its address, to be opened, when that is `https`. Keyword mode ends
/// either way.
pub(super) fn choose(w: WindowId, index: usize) -> Result<Option<String>, String> {
    let mode = MODE.with(|m| m.borrow_mut().take());
    let Some(mode) = mode.filter(|mode| mode.window == w) else {
        return Err("the address bar is not in a plugin's keyword or prefix mode".to_string());
    };
    with_shell(|s| s.suggestions.clear());
    push_state();
    let row = mode
        .rows
        .get(index)
        .ok_or_else(|| format!("plugin {} has no suggestion {index}", mode.plugin))?;
    match (&row.key, &row.url) {
        (Some(key), _) => plugin_hosts::run_plain_command(&mode.plugin, key.clone()).map(|()| None),
        (None, Some(url)) if url.as_str().starts_with("https://") => {
            Ok(Some(url.as_str().to_string()))
        }
        (None, Some(_)) => Err(format!(
            "plugin {} suggested an address that is not https",
            mode.plugin
        )),
        (None, None) => Err(format!("plugin {}'s suggestion has no action", mode.plugin)),
    }
}
