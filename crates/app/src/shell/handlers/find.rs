//! Results of find-in-page, and the end of a search for the event bus.

use super::*;

wrap_find_handler! {
    pub(super) struct TabFindHandler {}

    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            _identifier: i32,
            count: i32,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: i32,
            _final_update: i32,
        ) {
            let Some(w) = browser.as_deref().and_then(tab_window) else { return };
            let Some(browser_id) = browser.map(|b| b.identifier()) else { return };
            let is_active = with_shell(|s| {
                let active = s.win(w).tabs.active().and_then(|id| s.entries.get(&id))?;
                let matches = active.browser.as_ref()?.identifier() == browser_id;
                if matches {
                    s.win_mut(w).find = Some(UiFind { current: active_match_ordinal.max(0), count: count.max(0) });
                }
                Some(matches)
            });
            if is_active == Some(true) {
                push_state();
            }
        }
    }
}

/// Ends the search reported by `find.started`, if one is going on.
pub(in crate::shell) fn end_search(w: WindowId) {
    if let Some(tab) = with_shell(|s| s.win_mut(w).searching.take()) {
        emit(EventKind::FindEnded, || Event::FindEnded { tab });
    }
}
