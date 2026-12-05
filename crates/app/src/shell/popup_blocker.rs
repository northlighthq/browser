//! Pop-ups Chrome's blocker refused: a page that opens a window without a click gets
//! none, and the tab says so and offers to open it (ADR 0040).
//!
//! Chrome's blocker refuses such a window before CEF asks the browser
//! (`on_before_popup` never runs), and Alloy style has none of Chrome's UI for it; the
//! patched libcef reports each refusal (`contents::report_blocked_popups`). Without
//! the patch the pop-ups are still blocked, silently, and the browser says so once on
//! standard error.
//!
//! The answer is Chromium's `POPUPS` content setting of the tab's top-level site,
//! remembered per site like any permission (`site_permissions`). It is never allowed
//! for every site: a page with pop-ups allowed may also navigate the window that
//! framed it (Blink's framebusting check), so a global allow would weaken a protection
//! for every page. "Open" without remembering opens the latest blocked address in a
//! new tab of the opener's session; that tab has no `window.opener`, which a page whose
//! pop-up depends on it gets only by being allowed and opening it again.

use super::*;

/// Asks the patched libcef to report blocked pop-ups; says once on standard error
/// when it cannot.
pub(super) fn report_blocked_popups() {
    if !contents::report_blocked_popups(on_blocked) {
        eprintln!(
            "warning: this libcef cannot report blocked pop-ups; they stay blocked without a notice"
        );
    }
}

/// Called by libcef on the UI thread while Chromium decides about the window: posts
/// the report, since nothing may call into CEF from here.
fn on_blocked(popup: contents::BlockedPopup) {
    let mut task = BlockedPopupTask::new(Arc::new(Mutex::new(Some(popup))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a blocked pop-up to the UI thread");
    }
}

wrap_task! {
    struct BlockedPopupTask {
        popup: Arc<Mutex<Option<contents::BlockedPopup>>>,
    }

    impl Task {
        fn execute(&self) {
            // A poisoned lock still holds the report: taking it out cannot leave it
            // half-written.
            let popup = self.popup.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(popup) = popup {
                blocked(popup);
            }
        }
    }
}

/// Applies the remembered answer for the opener's site to a blocked pop-up, or asks
/// in its tab. A pop-up of a page that is not a tab (a pop-up window's) stays blocked.
fn blocked(popup: contents::BlockedPopup) {
    let opener = with_shell(|s| {
        s.entries.iter().find_map(|(&id, e)| {
            let ours = e
                .browser
                .as_ref()
                .is_some_and(|b| b.identifier() == popup.browser_id);
            ours.then(|| (id, governor::origin(&e.url).map(str::to_string)))
        })
    });
    let Some((tab, origin)) = opener else {
        return;
    };
    // Only an http(s) page can have pop-ups allowed: the setting is kept per site.
    let Some(origin) = origin else {
        return;
    };
    match remembered_verdict(tab, &origin, &[Permission::Popups]) {
        // Chromium holds the allow once the session's context applied it; until then
        // its blocker still refuses, and the remembered answer opens the pop-up.
        Verdict::Allow => open_blocked_popup(tab, popup),
        Verdict::Block => {
            remember_permission(tab, &origin, Permission::Popups.words(), false, true, None)
        }
        Verdict::Ask => ask_about_popup(tab, origin, popup),
    }
}

/// Opens blocked pop-up `popup` of tab `tab` in a new tab of the same session and
/// group, after the tab's own (from a task, as for any pop-up). Only an http(s)
/// address is opened: a blank, `javascript:`, `data:` or `blob:` pop-up is the
/// opener's to fill or run, and means nothing in a tab of its own (the prompt says so).
pub(super) fn open_blocked_popup(tab: TabId, popup: contents::BlockedPopup) {
    let Some(w) = with_shell(|s| s.window_of_tab(tab)) else {
        return;
    };
    if opened_host(&popup.url).is_none() {
        let scheme = popup.url.split_once(':').map_or("", |(scheme, _)| scheme);
        eprintln!("warning: not opening a blocked pop-up to a {scheme}: address in a tab");
        return;
    }
    let Some((session, group)) = with_shell(|s| s.entries.get(&tab).map(|e| (e.session, e.group)))
    else {
        return;
    };
    open_in_session(w, popup.url, session, group);
}

/// The host (and port) an http(s) pop-up address goes to; `None` for any other.
fn opened_host(url: &str) -> Option<&str> {
    // The host alone: user info before an `@` would let a page name another site.
    governor::origin(url)
        .and_then(|o| o.split_once("://"))
        .map(|(_, authority)| {
            authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host)
        })
}

/// What the prompt about `count` blocked pop-ups, the latest to `url`, says.
pub(super) fn popup_message(url: &str, count: u32) -> String {
    let Some(target) = opened_host(url) else {
        return format!(
            "tried to open {} without a click. Blocked; only allowing this site's pop-ups lets the page open {}.",
            if count > 1 {
                format!("{count} pop-ups")
            } else {
                "a pop-up".to_string()
            },
            if count > 1 { "them" } else { "it" },
        );
    };
    match count {
        0 | 1 => format!("tried to open a pop-up to {target} without a click. It was blocked."),
        n => format!(
            "tried to open {n} pop-ups without a click, the latest to {target}. They were blocked."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_popup_names_the_host_it_was_going_to() {
        assert_eq!(
            popup_message("https://ads.example:8443/landing?id=1", 1),
            "tried to open a pop-up to ads.example:8443 without a click. It was blocked."
        );
    }

    #[test]
    fn several_popups_count_them_and_name_the_latest() {
        assert_eq!(
            popup_message("http://b.example/", 3),
            "tried to open 3 pop-ups without a click, the latest to b.example. They were blocked."
        );
    }

    #[test]
    fn several_popups_without_an_http_address_are_counted() {
        assert_eq!(
            popup_message("about:blank", 2),
            "tried to open 2 pop-ups without a click. Blocked; only allowing this site's pop-ups lets the page open them."
        );
    }

    #[test]
    fn user_info_cannot_pose_as_the_host() {
        assert_eq!(
            popup_message("https://bank.example:pw@evil.example/login", 1),
            "tried to open a pop-up to evil.example without a click. It was blocked."
        );
    }

    #[test]
    fn a_popup_without_an_http_address_says_only_an_allow_opens_it() {
        for url in [
            "about:blank",
            "data:text/html,https://bank.example/",
            "",
            "blob:https://a.example/x",
        ] {
            assert_eq!(
                popup_message(url, 1),
                "tried to open a pop-up without a click. Blocked; only allowing this site's pop-ups lets the page open it.",
                "{url}"
            );
        }
    }
}
