// Sheets that ask or tell: a page's dialog or permission request, and the browser's
// notices.

import { createSignal, For, onMount, Show } from "solid-js";
import { shownAddress } from "../app/address";
import type { RememberScope } from "../bindings/RememberScope";
import type { UiPluginNotice } from "../bindings/UiPluginNotice";
import type { UiPrompt } from "../bindings/UiPrompt";
import type { UiLockedSaves } from "../bindings/UiLockedSaves";
import type { UiRestoreOffer } from "../bindings/UiRestoreOffer";
import type { UiWarning } from "../bindings/UiWarning";
import type { WarningAnswer } from "../bindings/WarningAnswer";
import { send } from "../app/bridge";
import { showSettingsCategory } from "../settings/view";

/** What the "remember" switch of a permission request says, by how long the answer is kept. */
const REMEMBER_LABELS: Record<RememberScope, string> = {
  site: "Remember for this site",
  private_session: "Remember until this private session ends",
  until_locked: "Remember until the container locks",
};

/**
 * A page dialog, permission request or blocked pop-up, always naming the site that asks.
 * A permission request's answer applies this time only unless the user turns on
 * "remember"; for a pop-up, remembering "Open" allows the site's pop-ups.
 */
export function PromptSheet(props: { prompt: UiPrompt }) {
  let input: HTMLInputElement | undefined;
  let primary!: HTMLButtonElement;
  const [remember, setRemember] = createSignal(false);
  const answer = (accept: boolean) =>
    send({
      cmd: "answer_prompt",
      id: props.prompt.id,
      accept,
      text: accept ? (input?.value ?? "") : "",
      remember: props.prompt.remember !== null && remember(),
    });
  const site = () => shownAddress(props.prompt.origin, false) || props.prompt.origin || "This page";
  const labels = () => {
    switch (props.prompt.kind) {
      case "permission":
        return { accept: "Allow", decline: "Block" };
      case "popup":
        return { accept: "Open", decline: "Keep blocked" };
      case "leave":
        return { accept: "Leave", decline: "Stay" };
      case "alert":
        return { accept: "OK", decline: null };
      case "print":
        return { accept: "Save as PDF", decline: "Cancel" };
      default:
        return { accept: "OK", decline: "Cancel" };
    }
  };
  onMount(() => queueMicrotask(() => (input ?? primary).focus()));

  return (
    <section class="sheet prompt" role="alertdialog" aria-label={`${site()} asks`}>
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site">{site()}</div>
      <p class="prompt-message">
        {props.prompt.kind === "permission" ? `wants to ${props.prompt.message}` : props.prompt.message}
      </p>
      <Show when={props.prompt.remember}>
        {(scope) => (
          <label class="prompt-remember">
            <span>{REMEMBER_LABELS[scope()]}</span>
            <input type="checkbox" class="switch-input" checked={remember()} onChange={(e) => setRemember(e.currentTarget.checked)} />
          </label>
        )}
      </Show>
      <Show when={props.prompt.kind === "prompt"}>
        <input
          ref={input}
          class="prompt-input"
          type="text"
          value={props.prompt.defaultText}
          aria-label="Answer"
          onKeyDown={(e) => {
            if (e.key === "Enter") answer(true);
            else if (e.key === "Escape") answer(false);
          }}
        />
      </Show>
      <div class="prompt-actions">
        <Show when={labels().decline}>
          {(text) => (
            <button class="button" onClick={() => answer(false)}>
              {text()}
            </button>
          )}
        </Show>
        <button ref={primary} class="button primary" onClick={() => answer(true)}>
          {labels().accept}
        </button>
      </div>
    </section>
  );
}

/**
 * A scam warning about the active tab's page: the site and the fact the browser found.
 * Its buttons are the browser's own; the page never sees them.
 */
export function WarningSheet(props: { warning: UiWarning }) {
  const answer = (answer: WarningAnswer) => send({ cmd: "answer_warning", id: props.warning.id, answer });
  return (
    <section class="sheet prompt warning" role="alertdialog" aria-label={`Warning about ${props.warning.site}`}>
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site warning-site">{props.warning.site}</div>
      <p class="prompt-message">{props.warning.text}</p>
      <Show when={props.warning.detail}>{(detail) => <code class="warning-detail">{detail()}</code>}</Show>
      <Show
        when={props.warning.stopped}
        fallback={
          <div class="prompt-actions">
            <button class="button" onClick={() => answer("dismiss")}>
              Dismiss
            </button>
            <button class="button primary" onClick={() => answer("close_tab")}>
              Close tab
            </button>
          </div>
        }
      >
        <div class="prompt-actions stacked">
          <button class="button" onClick={() => answer("continue")}>
            Continue to {props.warning.site}
          </button>
          <Show when={props.warning.goTo}>
            {(site) => (
              <button class="button" onClick={() => answer("go_to")}>
                Go to {site()}
              </button>
            )}
          </Show>
          <button class="button primary" onClick={() => answer("go_back")}>
            Go back
          </button>
        </div>
      </Show>
    </section>
  );
}

/** The tabs a protected container had open, offered once it is unlocked again. */
export function RestoreSheet(props: { offer: UiRestoreOffer }) {
  const answer = (restore: boolean) => send({ cmd: "restore_container_tabs", container: props.offer.container, restore });
  return (
    <section class="sheet prompt" role="alertdialog" aria-label={`Tabs of ${props.offer.name}`}>
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site">{props.offer.name}</div>
      <p class="prompt-message">
        {props.offer.tabs === 1 ? "had 1 tab open when it was locked." : `had ${props.offer.tabs} tabs open when it was locked.`}
      </p>
      <div class="prompt-actions">
        <button class="button" onClick={() => answer(false)}>
          Not now
        </button>
        <button class="button primary" onClick={() => answer(true)}>
          Open them again
        </button>
      </div>
    </section>
  );
}

/**
 * Logins saved while the saved passwords were locked, merged at the unlock: how many were
 * added and how many wait for a decision, with the way to the review list. It does not
 * block anything and stays until dismissed.
 */
export function LockedSavesSheet(props: { saves: UiLockedSaves }) {
  const dismiss = () => send({ cmd: "passwords", action: { do: "dismiss_locked_saves" } });
  const count = (n: number) => (n === 1 ? "1 login" : `${n} logins`);
  const text = () => {
    const { added, toDecide } = props.saves;
    const parts = [];
    if (added > 0) parts.push(`${count(added)} saved while locked ${added === 1 ? "was" : "were"} added.`);
    if (toDecide > 0) parts.push(`${count(toDecide)} saved while locked ${toDecide === 1 ? "needs" : "need"} your decision.`);
    return parts.join(" ");
  };
  return (
    <section class="sheet prompt locked-saves" role="status" aria-label="Logins saved while locked">
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site">Saved passwords</div>
      <p class="prompt-message">{text()}</p>
      <div class="prompt-actions">
        <button class="button" onClick={dismiss}>
          Dismiss
        </button>
        <button
          class="button primary"
          onClick={() => {
            dismiss();
            showSettingsCategory("passwords");
          }}
        >
          Manage
        </button>
      </div>
    </section>
  );
}

/** A notice from a plugin, named after it; its text is the plugin's, shown as plain
 * text. A button runs one of the plugin's commands. */
export function PluginNoticeSheet(props: { notice: UiPluginNotice }) {
  const answer = (command: string | null) => send({ cmd: "plugin_notice", id: props.notice.id, command });
  return (
    <section class="sheet prompt notice plugin-notice" role="status" data-plugin={props.notice.plugin}>
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site">{props.notice.name}</div>
      <p class="prompt-message">{props.notice.text}</p>
      <div class="prompt-actions">
        <For each={props.notice.actions}>
          {(a) => (
            <button class="button" onClick={() => answer(a.command)}>
              {a.title}
            </button>
          )}
        </For>
        <button class="button primary" onClick={() => answer(null)}>
          OK
        </button>
      </div>
    </section>
  );
}

/** A notice from the browser, until the user dismisses it. */
export function NoticeSheet(props: { notice: string }) {
  return (
    <section class="sheet prompt notice" role="alert">
      <span class="grabber" aria-hidden="true" />
      <p class="prompt-message">{props.notice}</p>
      <div class="prompt-actions">
        <button class="button primary" onClick={() => send({ cmd: "dismiss_notice" })}>
          OK
        </button>
      </div>
    </section>
  );
}
