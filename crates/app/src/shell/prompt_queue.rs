//! Questions waiting for the user: page dialogs (`alert`, `confirm`, `prompt`,
//! `beforeunload`) and permission requests, shown by the UI page while their tab is active.
//!
//! Each CEF callback is answered exactly once: by the user's answer, or declined when its
//! tab closes or navigates. Permission answers are remembered for the lock card.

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
}

pub(super) enum PromptReply {
    Js(JsdialogCallback),
    Permission(PermissionPromptCallback),
    /// The callback and the media types requested, granted as a whole or not at all.
    Media(MediaAccessCallback, u32),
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
    push_state();
}

/// Sends the user's answer to the page or permission request.
fn reply(reply: PromptReply, accept: bool, text: &str) {
    match reply {
        PromptReply::Js(callback) => callback.cont(i32::from(accept), Some(&CefString::from(text))),
        PromptReply::Permission(callback) => callback.cont(if accept {
            PermissionRequestResult::ACCEPT
        } else {
            PermissionRequestResult::DENY
        }),
        PromptReply::Media(callback, requested) if accept => callback.cont(requested),
        PromptReply::Media(callback, _) => callback.cancel(),
    }
}

/// Answers prompt `id`. Returns an error if no such prompt is waiting.
pub(super) fn answer_prompt(id: u32, accept: bool, text: &str) -> Result<(), String> {
    let prompt = with_shell(|s| {
        let index = s.prompts.iter().position(|p| p.id == id)?;
        Some(s.prompts.remove(index))
    })
    .ok_or_else(|| format!("cannot answer prompt {id}: no such prompt"))?;
    if prompt.kind == PromptKind::Permission {
        remember_permission(prompt.tab, &prompt.origin, &prompt.message, accept, false);
        if !accept {
            permission_refused(prompt.tab, &prompt.origin, &prompt.message);
        }
    }
    reply(prompt.reply, accept, text);
    push_state();
    Ok(())
}

/// Remembers an answer to a permission request of tab `tab`'s page for the lock card.
pub(super) fn remember_permission(
    tab: TabId,
    origin: &str,
    what: &str,
    allowed: bool,
    automatic: bool,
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
        reply(prompt.reply, false, "");
    }
    push_state();
}
