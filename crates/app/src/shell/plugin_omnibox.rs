//! Plugins' address-bar keyword mode (`omnibox.keyword`, `navigation::keyword`).
//!
//! When what the user typed is a granted plugin's keyword, a space and more, the text
//! after the space goes to that plugin only (`omnibox_input`, numbered), the browser
//! asks no search engine for it, and the plugin's answer (`omnibox_suggestions`, at
//! most six rows) replaces the list, attributed to it. An answer to older input is
//! dropped. Choosing a row runs the plugin's command with the row's key, with no page
//! data, or opens the row's `https` address. Nothing typed in a private tab or a
//! protected container's tab enters keyword mode, and anything typed outside keyword
//! mode never reaches a plugin.

use super::*;
use crate::navigation::keyword;
use ipc::request::SuggestionRow;
use std::collections::BTreeSet;

/// Most rows of a plugin's answer shown (widgets, section 3.4).
const MAX_ROWS: usize = 6;

/// The address bar in a plugin's keyword mode.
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
    /// Plugins already told that their keyword is taken, with that keyword.
    static TAKEN_TOLD: RefCell<BTreeSet<(String, String)>> = const { RefCell::new(BTreeSet::new()) };
    /// Plugins already told that their rows' package icons are not shown.
    static ICON_TOLD: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// The keywords in use: those of plugins holding `omnibox.keyword`, without the ones
/// a search engine of the user has. A plugin that loses its keyword is told once, in
/// the log and with a notice of its own.
fn keywords() -> Vec<keyword::Keyword> {
    let plugins = plugin_hosts::keywords();
    let engines: Vec<String> = with_shell(|s| {
        s.custom_engines
            .iter()
            .filter_map(|e| e.keyword.clone())
            .collect()
    });
    let pairs: Vec<(&str, &str)> = plugins
        .iter()
        .map(|(k, id)| (k.as_str(), id.as_str()))
        .collect();
    let engines: Vec<&str> = engines.iter().map(String::as_str).collect();
    let (used, taken) = keyword::assign(&pairs, &engines);
    for t in taken {
        let first = TAKEN_TOLD.with(|told| {
            told.borrow_mut()
                .insert((t.plugin.clone(), t.keyword.clone()))
        });
        if first {
            eprintln!(
                "warning: plugin {}: its address-bar keyword {:?} is taken by {}; typing it does not reach the plugin",
                t.plugin, t.keyword, t.by
            );
            plugin_hosts::notify(
                &t.plugin,
                &format!(
                    "Its address-bar keyword \"{}\" is taken by {}, so typing it does not reach this plugin.",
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
    used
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
/// keyword mode: the text after the keyword went to that plugin (when it is text a
/// message may carry), and the caller asks nobody else. False otherwise, which ends
/// keyword mode; always while typing is `hidden` (`typing_is_hidden`).
pub(super) fn typed(w: WindowId, input: &str, hidden: bool) -> bool {
    let found = if hidden {
        None
    } else {
        let keywords = keywords();
        keyword::split(input, &keywords).map(|(k, text)| (k.plugin.clone(), text.to_string()))
    };
    let Some((plugin, text)) = found else {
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
            if !plugin_hosts::omnibox_input(&plugin, input, text) {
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
/// keyword input, and the caller opens or searches it. Otherwise the typed text is
/// never opened or searched: the plugin's first row is chosen (see `choose`), or
/// nothing happens while it has not answered. Always `None` while typing is `hidden`
/// (`typing_is_hidden`).
pub(super) fn enter(
    w: WindowId,
    input: &str,
    hidden: bool,
) -> Option<Result<Option<String>, String>> {
    if hidden || keyword::split(input, &keywords()).is_none() {
        return None;
    }
    let answered = MODE.with(|m| {
        m.borrow()
            .as_ref()
            .is_some_and(|mode| mode.window == w && !mode.rows.is_empty())
    });
    Some(if answered { choose(w, 0) } else { Ok(None) })
}

/// Ends window `w`'s keyword mode, if it is in one, and clears the plugin's rows.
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

/// The name of the plugin whose keyword mode window `w`'s address bar is in.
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
        return Err("the address bar is not in a plugin's keyword mode".to_string());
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
