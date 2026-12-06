//! Permission requests from pages. Alloy shows no prompts of its own, so each request is
//! asked in the UI (see `prompt_queue`) unless the user remembered an answer for the
//! site (`site_permissions`). A request that `prompts` cannot describe, for something
//! the browser cannot provide, or one the page presses on the user
//! (`permission_pressed`), is denied without asking. A request for the screen in a
//! Wayland session is one the browser cannot provide, and a notice says why.

use super::*;

wrap_permission_handler! {
    pub(in crate::shell) struct PromptPermissionHandler;

    impl PermissionHandler {
        // Media requests (camera, microphone, screen) are never recorded by Chromium:
        // each one reaches this handler.
        fn on_request_media_access_permission(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            let tab = browser.and_then(|b| tab_of(b));
            match request(tab, &origin, prompts::media_kinds(requested_permissions)) {
                Request::Ask(tab, kinds)
                    if permission_pressed(tab, &origin, &permissions::sentence(&kinds)) =>
                {
                    callback.cancel()
                }
                Request::Ask(tab, kinds) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    permissions::sentence(&kinds),
                    String::new(),
                    PromptReply::Media(callback.clone(), requested_permissions, kinds),
                ),
                Request::Allow => callback.cont(requested_permissions),
                Request::Deny => callback.cancel(),
            }
            1
        }

        // Chromium records the answer to these as a content setting and answers later
        // requests itself until `site_permissions` clears it.
        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 1 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            let tab = browser.and_then(|b| tab_of(b));
            let kinds = prompts::permission_kinds(requested_permissions);
            let undescribed = kinds.is_err();
            let described = kinds.clone().unwrap_or_default();
            match request(tab, &origin, kinds) {
                Request::Ask(tab, kinds)
                    if permission_pressed(tab, &origin, &permissions::sentence(&kinds)) =>
                {
                    callback.cont(PermissionRequestResult::DENY);
                    // Chromium recorded the denial; it lasts this visit only.
                    note_visit_answer(tab, &origin, &described);
                }
                Request::Ask(tab, kinds) => queue_prompt(
                    tab,
                    PromptKind::Permission,
                    origin,
                    permissions::sentence(&kinds),
                    String::new(),
                    PromptReply::Permission(callback.clone(), kinds),
                ),
                answer => {
                    let allowed = answer == Request::Allow;
                    callback.cont(if allowed {
                        PermissionRequestResult::ACCEPT
                    } else {
                        PermissionRequestResult::DENY
                    });
                    // Chromium recorded the answer; it lasts the visit unless it is a
                    // remembered one Chromium may keep.
                    if let Some(tab) = tab {
                        if undescribed {
                            note_undescribed_denial(tab, &origin, requested_permissions);
                        } else if visit_only(
                            tab,
                            remembered_verdict(tab, &origin, &described) != Verdict::Ask,
                        ) {
                            note_visit_answer(tab, &origin, &described);
                        }
                    }
                }
            }
            1
        }
    }
}

/// What to do with a request.
#[derive(PartialEq, Eq)]
enum Request {
    /// Ask the user in the tab.
    Ask(TabId, Vec<Permission>),
    /// Allowed without asking: every permission is remembered as allowed.
    Allow,
    /// Denied without asking: something remembered as blocked or blocked for every site,
    /// something the browser cannot describe or provide, or a request from a browser
    /// that is not a tab.
    Deny,
}

/// Decides a request of `origin` from `tab` for `kinds` (the bits it could not describe
/// on error), and notes an automatic denial for the lock card.
fn request(tab: Option<TabId>, origin: &str, kinds: Result<Vec<Permission>, u32>) -> Request {
    let kinds = match kinds {
        Ok(kinds) => kinds,
        Err(unknown) => {
            eprintln!(
                "warning: denied a permission request from {origin} for unsupported permissions {unknown:#x}"
            );
            if let Some(tab) = tab {
                remember_permission(tab, origin, UNDESCRIBED_PERMISSION, false, true, None);
            }
            return Request::Deny;
        }
    };
    let Some(tab) = tab else {
        return Request::Deny;
    };
    let wayland_session = with_shell(|s| s.wayland_session);
    if let Some((permission, why)) = kinds
        .iter()
        .find_map(|p| p.unavailable_in(wayland_session).map(|why| (p, why)))
    {
        remember_permission(tab, origin, permission.words(), false, true, Some(why));
        if *permission == Permission::Screen {
            screen_unavailable();
        }
        return Request::Deny;
    }
    match remembered_verdict(tab, origin, &kinds) {
        Verdict::Allow => Request::Allow,
        Verdict::Block => Request::Deny,
        // Blocked for every site in the settings: denied without asking. A default can
        // only deny; nothing is ever allowed without a remembered answer.
        Verdict::Ask if blocked_by_default(&kinds) => {
            for p in &kinds {
                remember_permission(tab, origin, p.words(), false, true, None);
            }
            Request::Deny
        }
        Verdict::Ask => Request::Ask(tab, kinds),
    }
}

/// Says why a page asking for the screen got nothing: Chromium would hand it a picture
/// that ends at once, which looks like a broken site. The same text again keeps the
/// notice already shown (`notices::Queue::push`).
fn screen_unavailable() {
    eprintln!(
        "warning: refused a request for the screen: {}",
        permissions::SCREEN_IN_WAYLAND
    );
    with_shell(|s| {
        s.notices
            .push(Level::Info, Topic::ScreenSharing, SCREEN_SHARING_NOTICE)
    });
    push_state();
}

/// The notice for a page that asked for the screen in a Wayland session.
const SCREEN_SHARING_NOTICE: &str = "This page asked to share your screen, but screen sharing isn't available in Wayland sessions yet. To share a screen, the desktop has to recognise the app asking, and this browser keeps itself closed to other programs to protect your data, which also stops that check. The page was not given your screen.";

/// What the lock card says a site asked for when the browser could not describe it.
const UNDESCRIBED_PERMISSION: &str = "use something the browser cannot describe";
