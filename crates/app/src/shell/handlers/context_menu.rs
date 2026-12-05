//! CEF's context menu requests for pages, the UI page and the divider. CEF's own menu never
//! shows: pages get our menu (see `menu`), the UI page asks for its menus itself.

use super::*;

/// Gives CEF's own menu model an entry if it has none, so that CEF calls
/// `run_context_menu`, which replaces the menu; the entry is never shown.
fn keep_model_non_empty(model: &MenuModel) {
    if model.count() == 0 {
        model.add_item(menus::NATIVE_ID_FIRST, Some(&CefString::from("")));
    }
}

/// Most spelling suggestions shown, as in Chromium's own menu.
pub(in crate::shell) const MAX_SPELLING_SUGGESTIONS: usize = 5;

wrap_context_menu_handler! {
    pub(super) struct TabContextMenuHandler {}

    impl ContextMenuHandler {
        // CEF's own menu is never shown (`run_context_menu` dismisses it), but it must
        // not be empty: CEF skips `run_context_menu` for an empty model.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                keep_model_non_empty(model);
            }
        }

        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            let Some(w) = browser.as_deref().and_then(tab_window) else {
                return 0;
            };
            // CEF waits for exactly one answer; its menu is replaced, so it is
            // dismissed at once and ours is shown separately.
            if let Some(callback) = callback {
                callback.cancel();
            }
            if let (Some(browser), Some(params)) = (browser, params) {
                open_page_menu(w, browser, frame.as_deref(), params);
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    pub(in crate::shell) struct UiContextMenuHandler;

    impl ContextMenuHandler {
        // The UI page opens its own menus; Chromium's (back, reload, print, view source
        // of the UI page) must never appear, even if the page fails to.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                model.clear();
            }
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    pub(in crate::shell) struct DividerContextMenuHandler {
        window: WindowId,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                keep_model_non_empty(model);
            }
        }

        // The divider's bridge may only move the split, so its menu is opened here, in
        // the browser process, rather than by the divider page.
        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            let Some(w) = browser.as_deref().and_then(browser_window) else {
                return 0;
            };
            if let Some(callback) = callback {
                callback.cancel();
            }
            let Some(params) = params else { return 1 };
            let (x, y) = (params.xcoord(), params.ycoord());
            let Some(view) = with_shell(|s| s.win(w).divider.as_ref().map(|(v, _)| View::from(v))) else {
                return 1;
            };
            let data = MenuData {
                keymap: with_shell(|s| s.keymap.clone()),
                ..MenuData::default()
            };
            let built = menus::build(&[Context::Divider], &Facts::default(), &data);
            let anchor = Anchor { view, x, y, opener: Opener::Divider, keep_focus: false };
            show_menu(w, MenuSubject::Divider, built, Context::Divider, anchor);
            1
        }
    }
}
