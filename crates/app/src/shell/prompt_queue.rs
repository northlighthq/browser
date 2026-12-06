//! Questions waiting for the user: page dialogs (`alert`, `confirm`, `prompt`,
//! `beforeunload`), permission requests and print jobs, shown by the UI page while their
//! tab is active.
//!
//! Each CEF callback is answered exactly once: by the user's answer, or declined when its
//! tab closes or navigates. Permission answers are noted for the lock card, and those the
//! user chose to remember for the site are kept (`site_permissions`).

use super::*;

/// A question waiting for the user: a page dialog or a permission request. Its CEF
/// callback is answered exactly once, by `answer_prompt` or `drop_prompts`.
pub(super) struct Prompt {
    pub(super) id: u32,
    pub(super) tab: TabId,
    pub(super) kind: PromptKind,
    /// Who asks: the page's origin (`https://host`).
    pub(super) origin: String,
    pub(super) message: String,
    pub(super) default_text: String,
    reply: PromptReply,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum PromptKind {
    Alert,
    Confirm,
    Prompt,
    /// "Leave this page?" from a `beforeunload` handler.
    Leave,
    Permission,
    /// A pop-up the page opened without a click was blocked (`popup_blocker`).
    Popup,
    /// A print job, to save as a PDF (printers are not supported, `handlers/print.rs`).
    Print,
    /// A link to another program (`external_links`): "Open" hands it to the desktop.
    External,
    /// A link to another program that is never opened; the message says why.
    ExternalRefused,
}

pub(super) enum PromptReply {
    Js(JsdialogCallback),
    /// The callback and what is asked for.
    Permission(PermissionPromptCallback, Vec<Permission>),
    /// The callback, the media types requested, granted as a whole or not at all, and
    /// what they ask for.
    Media(MediaAccessCallback, u32, Vec<Permission>),
    /// The latest pop-up blocked in the tab, and how many were blocked while the
    /// question waited; "Open" opens the latest.
    Popup(contents::BlockedPopup, u32),
    /// The print dialog's callback: continued with the default settings to save the job.
    Print(PrintDialogCallback),
    /// The address of a link to another program; "Open" hands it to the desktop.
    External(String),
    /// Nothing to answer: the link is not opened whatever the answer.
    ExternalRefused,
}

impl Prompt {
    /// What a permission request asks for; empty for a page dialog.
    pub(super) fn permissions(&self) -> &[Permission] {
        match &self.reply {
            PromptReply::Js(_)
            | PromptReply::Print(_)
            | PromptReply::External(_)
            | PromptReply::ExternalRefused => &[],
            PromptReply::Permission(_, kinds) | PromptReply::Media(_, _, kinds) => kinds,
            PromptReply::Popup(..) => &[Permission::Popups],
        }
    }
}

/// The prompt shown for the active tab.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPrompt<'a> {
    pub(super) id: u32,
    pub(super) kind: PromptKind,
    pub(super) origin: &'a str,
    pub(super) message: &'a str,
    pub(super) default_text: &'a str,
    /// How long the answer is kept if the user asks to remember it; `None` when it
    /// cannot be remembered (a page dialog, screen capture).
    pub(super) remember: Option<RememberScope>,
    /// What a permission request asks for, so the UI can show each one's symbol; empty
    /// for a page dialog.
    pub(super) permissions: &'a [Permission],
}

/// Queues a question for the user; the UI shows it when its tab is active.
pub(super) fn queue_prompt(
    tab: TabId,
    kind: PromptKind,
    origin: String,
    message: String,
    default_text: String,
    reply: PromptReply,
) {
    with_shell(|s| {
        s.next_prompt = s.next_prompt.wrapping_add(1);
        let id = s.next_prompt;
        s.prompts.push(Prompt {
            id,
            tab,
            kind,
            origin,
            message,
            default_text,
            reply,
        });
    });
    // The question is asked in the sidebar, which the page's fullscreen hides.
    leave_tab_fullscreen(tab);
    push_state();
}

/// Sends the user's answer to the page or permission request. A permission prompt's
/// answer is recorded by Chromium, for the visit only unless `remembered` (see
/// `site_permissions`).
fn reply(prompt: Prompt, accept: bool, text: &str, remembered: bool) {
    match prompt.reply {
        PromptReply::Js(callback) => callback.cont(i32::from(accept), Some(&CefString::from(text))),
        PromptReply::Permission(callback, kinds) => {
            callback.cont(if accept {
                PermissionRequestResult::ACCEPT
            } else {
                PermissionRequestResult::DENY
            });
            if visit_only(prompt.tab, remembered) {
                note_visit_answer(prompt.tab, &prompt.origin, &kinds);
            }
        }
        PromptReply::Media(callback, requested, _) if accept => callback.cont(requested),
        PromptReply::Media(callback, _, _) => callback.cancel(),
        // The pop-up is blocked already; "Open" opens it now, from the browser.
        PromptReply::Popup(popup, _) if accept => open_blocked_popup(prompt.tab, popup),
        PromptReply::Popup(..) => {}
        PromptReply::Print(callback) if accept => match print_settings_create() {
            Some(mut settings) => {
                default_print_settings(&mut settings);
                callback.cont(Some(&mut settings));
            }
            None => {
                eprintln!("error: printing cancelled: cannot create print settings");
                callback.cancel();
            }
        },
        PromptReply::Print(callback) => callback.cancel(),
        PromptReply::External(url) if accept => open_external(url),
        PromptReply::External(_) | PromptReply::ExternalRefused => {}
    }
}

/// Asks in tab `tab` whether to open `popup`, blocked on a page of `origin`. A question
/// about the same site already waiting in the tab takes the newer pop-up instead of
/// queuing another, so a page that opens many asks once.
pub(super) fn ask_about_popup(tab: TabId, origin: String, popup: contents::BlockedPopup) {
    let message = |popup: &contents::BlockedPopup, count: u32| popup_message(&popup.url, count);
    let merged = with_shell(|s| {
        let waiting = s
            .prompts
            .iter_mut()
            .find(|p| p.tab == tab && p.kind == PromptKind::Popup && p.origin == origin)?;
        let PromptReply::Popup(_, count) = &waiting.reply else {
            return None;
        };
        let count = count.saturating_add(1);
        waiting.message = message(&popup, count);
        waiting.reply = PromptReply::Popup(popup.clone(), count);
        Some(())
    });
    if merged.is_some() {
        push_state();
        return;
    }
    queue_prompt(
        tab,
        PromptKind::Popup,
        origin,
        message(&popup, 1),
        String::new(),
        PromptReply::Popup(popup, 1),
    );
}

/// Answers prompt `id`; with `remember`, a permission request's answer is remembered
/// for the site. Returns an error if no such prompt is waiting, or if the answer could
/// not be remembered (it then applies this time only).
pub(super) fn answer_prompt(
    id: u32,
    accept: bool,
    text: &str,
    remember: bool,
) -> Result<(), String> {
    let prompt = with_shell(|s| {
        let index = s.prompts.iter().position(|p| p.id == id)?;
        Some(s.prompts.remove(index))
    })
    .ok_or_else(|| format!("cannot answer prompt {id}: no such prompt"))?;
    let asks_permission = matches!(prompt.kind, PromptKind::Permission | PromptKind::Popup);
    let remembered = if asks_permission && remember {
        remember_answer(prompt.tab, &prompt.origin, prompt.permissions(), accept)
            .map_err(|e| format!("cannot remember the answer for this site: {e}"))
    } else {
        Ok(())
    };
    // A remembered answer shows in the lock card as such, not as an answer given once.
    let once = !remember || remembered.is_err();
    if asks_permission && once {
        // A pop-up prompt's message describes what was blocked; the lock card names
        // the permission.
        let what = match prompt.kind {
            PromptKind::Popup => Permission::Popups.words(),
            _ => &prompt.message,
        };
        remember_permission(prompt.tab, &prompt.origin, what, accept, false, None);
    }
    if prompt.kind == PromptKind::Permission && !accept {
        permission_refused(prompt.tab, &prompt.origin, &prompt.message);
    }
    reply(prompt, accept, text, !once);
    push_state();
    remembered
}

/// Notes an answer to a permission request of tab `tab`'s page for the lock card, with
/// why it was given without asking when the browser cannot provide what was asked.
pub(super) fn remember_permission(
    tab: TabId,
    origin: &str,
    what: &str,
    allowed: bool,
    automatic: bool,
    reason: Option<&'static str>,
) {
    with_shell(|s| {
        let Some(session) = s.entries.get(&tab).map(|e| e.session) else {
            return;
        };
        prompts::remember(
            &mut s.permission_answers,
            prompts::Answer {
                session,
                origin: origin.to_string(),
                what: what.to_string(),
                allowed,
                automatic,
                reason,
            },
        );
    });
}

/// Declines every waiting prompt that `which` selects (its tab closed, navigated or
/// the page withdrew the request). Declining is the safe answer for all of them.
pub(super) fn drop_prompts(which: impl Fn(&Prompt) -> bool) {
    let dropped: Vec<Prompt> = with_shell(|s| {
        let (drop, keep) = std::mem::take(&mut s.prompts).into_iter().partition(&which);
        s.prompts = keep;
        drop
    });
    if dropped.is_empty() {
        return;
    }
    for prompt in dropped {
        reply(prompt, false, "", false);
    }
    push_state();
}
