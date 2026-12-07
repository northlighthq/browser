//! WebAuthn requests (security keys, passkeys, a phone) drawn by the browser instead of
//! Chrome's dialog (ADR 0073).
//!
//! The patched libcef reports each step of a request of one of the tabs' pages; the
//! step is checked (`security::webauthn`) and shown as a card under the address bar
//! while its tab is active, like the page's other questions. The user's answer goes
//! back with the step's generation, so an answer to a step that changed meanwhile is
//! refused. A PIN goes from the command straight to libcef: it is never kept in the
//! shell's state, pushed to the UI page or logged. Without the patch Chrome's own
//! dialog shows, and the browser says so once on standard error.

use super::*;
use crate::security::webauthn::{self, Action, Step};

/// A request waiting for the user, at its latest step.
pub(super) struct WebAuthnRequest {
    pub(super) request: i32,
    pub(super) generation: i32,
    pub(super) tab: TabId,
    pub(super) step: Step,
}

/// The request shown in the active tab, as the UI page draws it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiWebAuthn<'a> {
    pub(super) request: i32,
    pub(super) generation: i32,
    pub(super) step: &'a Step,
}

/// Asks the patched libcef to hand WebAuthn requests to the browser; says once on
/// standard error when it cannot.
pub(super) fn report_webauthn() {
    if !contents::report_webauthn(on_report) {
        eprintln!(
            "warning: this libcef cannot hand WebAuthn requests to the browser; Chrome's own dialog asks for security keys and passkeys"
        );
    }
}

/// Called by libcef on the UI thread inside Chromium's request code: posts the
/// report, since nothing may call into CEF from here.
fn on_report(report: contents::WebAuthnReport) {
    let mut task = WebAuthnTask::new(Arc::new(Mutex::new(Some(report))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post a WebAuthn step to the UI thread");
    }
}

wrap_task! {
    struct WebAuthnTask {
        report: Arc<Mutex<Option<contents::WebAuthnReport>>>,
    }

    impl Task {
        fn execute(&self) {
            // A poisoned lock still holds the report: taking it out cannot leave it
            // half-written.
            let report = self.report.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(report) = report {
                reported(report);
            }
        }
    }
}

/// Keeps the step a request is at, or forgets the request once it ended. A step that
/// cannot be shown (malformed, or of a page that is not a tab) cancels the request.
fn reported(report: contents::WebAuthnReport) {
    let Some(state) = report.state else {
        forget(report.request);
        return;
    };
    let tab = with_shell(|s| {
        s.entries.iter().find_map(|(&id, e)| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == report.browser_id)
                .then_some(id)
        })
    });
    let step = match (tab, webauthn::parse_step(&state)) {
        (Some(tab), Ok(step)) => Some((tab, step)),
        (None, _) => None,
        (Some(_), Err(e)) => {
            eprintln!("warning: a WebAuthn request was cancelled: {e}");
            None
        }
    };
    let Some((tab, step)) = step else {
        forget(report.request);
        contents::webauthn_act(
            report.request,
            report.generation,
            Action::Cancel.code(),
            None,
            None,
        );
        return;
    };
    let asks_pin = step.pin.is_some();
    let first = with_shell(|s| {
        let request = WebAuthnRequest {
            request: report.request,
            generation: report.generation,
            tab,
            step,
        };
        match s.webauthn.iter_mut().find(|r| r.request == report.request) {
            Some(r) => {
                *r = request;
                false
            }
            None => {
                s.webauthn.push(request);
                true
            }
        }
    });
    if first {
        // The card is in the sidebar, which the page's fullscreen hides.
        leave_tab_fullscreen(tab);
    }
    push_state();
    // A PIN is typed next: the card takes the keyboard, in the window showing it.
    if asks_pin {
        let view = with_shell(|s| {
            let w = s.window_of_tab(tab)?;
            (s.win(w).tabs.active() == Some(tab)).then(|| s.win(w).ui_view.clone())?
        });
        if let Some(view) = view {
            View::from(&view).request_focus();
        }
    }
}

/// Forgets request `request` (it ended, or its tab closed).
fn forget(request: i32) {
    let gone = with_shell(|s| {
        let before = s.webauthn.len();
        s.webauthn.retain(|r| r.request != request);
        before != s.webauthn.len()
    });
    if gone {
        push_state();
    }
}

/// Forgets the requests of tab `tab`, which closed: Chromium ends them with its page.
pub(super) fn forget_webauthn_of(tab: TabId) {
    with_shell(|s| s.webauthn.retain(|r| r.tab != tab));
}

/// Whether tab `tab` has a WebAuthn request waiting.
pub(super) fn webauthn_waits(s: &Shell, tab: TabId) -> bool {
    s.webauthn.iter().any(|r| r.tab == tab)
}

/// The request of tab `active`, for the UI page.
pub(super) fn webauthn_ui(s: &Shell, active: Option<TabId>) -> Option<UiWebAuthn<'_>> {
    s.webauthn
        .iter()
        .find(|r| Some(r.tab) == active)
        .map(|r| UiWebAuthn {
            request: r.request,
            generation: r.generation,
            step: &r.step,
        })
}

/// Carries out what the user chose on step `generation` of request `request`. Refused
/// when the request or step is no longer the one shown, when the action does not fit
/// the step, or when a PIN is too short or its confirmation differs.
pub(super) fn answer_webauthn(
    request: i32,
    generation: i32,
    answer: commands::WebAuthnAnswer,
) -> Result<(), String> {
    use commands::WebAuthnAnswer as A;
    let step = with_shell(|s| {
        s.webauthn
            .iter()
            .find(|r| r.request == request && r.generation == generation)
            .map(|r| r.step.clone())
    })
    .ok_or("the security key request changed or ended")?;
    let action = match &answer {
        A::Accept => Action::Accept,
        A::Cancel => Action::Cancel,
        A::OtherMechanism => Action::OtherMechanism,
        A::Mechanism { index } => Action::Mechanism(*index),
        A::Account { index } => Action::Account(*index),
        A::Pin { .. } => Action::Pin,
    };
    if !webauthn::fits(&step, action) {
        return Err("that does not fit the security key request's step".into());
    }
    let done = match answer {
        A::Pin { pin, confirmation } => {
            let rules = step.pin.as_ref().ok_or("no PIN is asked for")?;
            let pin = pin.into_secret();
            let confirmation = confirmation.map(commands::SecretText::into_secret);
            if !webauthn::pin_ok(rules, &pin.0, confirmation.as_ref().map(|c| c.0.as_str())) {
                return Err("the PIN is too short, too long or not repeated the same".into());
            }
            let pin = c_secret(&pin.0)?;
            let confirmation = match &confirmation {
                Some(c) => Some(c_secret(&c.0)?),
                None => None,
            };
            let confirmation = match &confirmation {
                Some(c) => Some(as_c(c)?),
                None => None,
            };
            contents::webauthn_act(
                request,
                generation,
                action.code(),
                Some(as_c(&pin)?),
                confirmation,
            )
        }
        _ => contents::webauthn_act(request, generation, action.code(), None, None),
    };
    if done {
        Ok(())
    } else {
        Err("the security key request no longer takes that answer".into())
    }
}

/// `bytes`, which `c_secret` wrote, as a C string.
fn as_c(bytes: &vault::Zeroizing<Vec<u8>>) -> Result<&std::ffi::CStr, String> {
    std::ffi::CStr::from_bytes_with_nul(bytes)
        .map_err(|_| "the PIN cannot be passed on".to_string())
}

/// `text` with a NUL at its end, in memory that is zeroed when dropped.
fn c_secret(text: &str) -> Result<vault::Zeroizing<Vec<u8>>, String> {
    if text.as_bytes().contains(&0) {
        return Err("the PIN holds a NUL character".into());
    }
    let mut bytes = vault::Zeroizing::new(Vec::with_capacity(text.len() + 1));
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
    Ok(bytes)
}
