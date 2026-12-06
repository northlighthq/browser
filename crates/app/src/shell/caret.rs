//! Caret browsing (F7): a caret in pages' text that the arrow keys move and Shift with
//! them selects, for reading and selecting without a mouse.
//!
//! It is Chromium's own feature, behind the preference
//! `settings.a11y.caretbrowsing.enabled`, which reaches Alloy-style views' renderers
//! when it is set on a request context; every session has a context of its own, so the
//! choice is set on each, and on a new one when it is ready. As in Chromium, F7 asks
//! before turning it on until the user says not to ask again: a stray F7 would
//! otherwise change how every page's arrow keys behave. A context that refuses the
//! preference turns the feature back off and says so.

use super::*;
use crate::security::privacy::Pref;

/// Chromium's preference for caret browsing (`prefs::kCaretBrowsingEnabled`).
const PREFERENCE: &str = "settings.a11y.caretbrowsing.enabled";

/// Sets the caret browsing choice on `context`: the preference when on, its default
/// (off) otherwise. Must run on the UI thread.
pub(super) fn apply_caret_browsing(context: &RequestContext) -> Result<(), String> {
    if with_shell(|s| s.caret_browsing) {
        set_preference(context, PREFERENCE, Pref::Bool(true))
    } else {
        reset_preference(context, PREFERENCE)
    }
}

/// Sets the choice on the default session and every ready private or container
/// session; the first failure is returned, after trying them all.
pub(super) fn apply_caret_browsing_everywhere() -> Result<(), String> {
    let mut contexts: Vec<RequestContext> =
        request_context_get_global_context().into_iter().collect();
    if contexts.is_empty() {
        return Err("there is no default session".to_string());
    }
    contexts.extend(with_shell(|s| {
        s.contexts
            .iter()
            .filter(|(k, _)| s.ready.contains(k))
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
    }));
    let mut first = Ok(());
    for context in &contexts {
        if let Err(e) = apply_caret_browsing(context)
            && first.is_ok()
        {
            first = Err(e);
        }
    }
    first
}

/// F7: turns caret browsing off, or on after asking the UI page while the user wants
/// to be asked (the answer comes back as `SetCaretBrowsing`).
pub(super) fn toggle_caret_browsing(w: WindowId) -> Result<(), String> {
    let (on, ask) = with_shell(|s| (s.caret_browsing, s.caret_browsing_ask));
    if on || !ask {
        return set_caret_browsing(!on);
    }
    let (view, subscriber) =
        with_shell(|s| (s.win(w).ui_view.clone(), s.win(w).subscriber.clone()));
    let (Some(view), Some(subscriber)) = (view, subscriber) else {
        return Err("cannot ask about caret browsing: the interface is not ready".to_string());
    };
    // The question takes the keyboard: it is answered next.
    View::from(&view).request_focus();
    send(&subscriber, r#"{"type":"caret-ask"}"#);
    Ok(())
}

/// Turns caret browsing on or off in every session. If a session refuses it, it is
/// turned back off everywhere and the user is told why.
pub(super) fn set_caret_browsing(on: bool) -> Result<(), String> {
    with_shell(|s| s.caret_browsing = on);
    if let Err(e) = apply_caret_browsing_everywhere() {
        with_shell(|s| {
            s.caret_browsing = false;
            s.notices.push(
                Level::Error,
                Topic::Accessibility,
                format!("Caret browsing is off: {e}."),
            );
        });
        if on && let Err(undo) = apply_caret_browsing_everywhere() {
            eprintln!("warning: cannot turn caret browsing back off: {undo}");
        }
        settings_changed(Setting::Shortcuts)?;
        return Err(format!("cannot turn caret browsing on: {e}"));
    }
    settings_changed(Setting::Shortcuts)
}

/// Whether F7 asks before turning caret browsing on.
pub(super) fn set_caret_browsing_ask(ask: bool) -> Result<(), String> {
    with_shell(|s| s.caret_browsing_ask = ask);
    settings_changed(Setting::Shortcuts)
}
