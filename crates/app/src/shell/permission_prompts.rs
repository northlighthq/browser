//! Permission requests and page dialogs asked in the UI.

use super::*;

wrap_task! {
    pub(super) struct OpenTabTask {
        url: String,
        session: Session,
        group: Option<GroupId>,
    }

    impl Task {
        fn execute(&self) {
            // The opener's group may have gone meanwhile; the session stays the same.
            let group = self.group.filter(|&g| with_shell(|s| s.spaces.group(g).is_some()));
            if let Err(e) = new_tab(&self.url, Open::FromOpener(self.session), group) {
                eprintln!("error: {e}");
            }
        }
    }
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
pub(super) fn reply(reply: PromptReply, accept: bool, text: &str) {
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
