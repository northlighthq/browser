// What the save card turns into once the user saved: a short confirmation that the
// browser closes after a moment, or why the password was not saved. A login saved while
// the saved passwords are locked says when it can be filled.

import { Match, Show, Switch } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import { CheckIcon, KeyIcon, LockIcon } from "../../components/icons";
import { act } from "./state";

/** The browser's reason, which starts in lower case, as a sentence. */
const sentence = (text: string) => (text ? text.charAt(0).toUpperCase() + text.slice(1) + (/[.!?]$/.test(text) ? "" : ".") : text);

export function SavedBody(props: { token: number; body: Extract<UiCard, { card: "saved" }> }) {
  const state = () => props.body.state;
  return (
    <Show when={state() !== "failed"} fallback={<SaveFailed token={props.token} error={props.body.error} />}>
      <SavedLine state={state()} site={props.body.site} />
    </Show>
  );
}

/** Why the password was not saved: a title, the reason under it, and Close below. */
function SaveFailed(props: { token: number; error: string | null }) {
  return (
    <div class="pw-saved-failed" aria-live="polite">
      <div class="pw-saved-head">
        <span class="pw-saved-icon">
          <KeyIcon size={15} />
        </span>
        <span class="pw-saved-title">Password not saved</span>
      </div>
      <p class="pw-saved-reason">{sentence(props.error ?? "")}</p>
      <div class="card-actions">
        <button class="button" onClick={() => act(props.token, { do: "cancel" })}>
          Close
        </button>
      </div>
    </div>
  );
}

/** The confirmation of a save, or the save under way. */
function SavedLine(props: { state: string; site: string }) {
  const state = () => props.state;
  return (
    <div class="pw-saved" aria-live="polite">
      <span class="pw-saved-icon" classList={{ done: state() === "saved", queued: state() === "queued" }}>
        <Switch fallback={<span class="vault-spinner small" aria-hidden="true" />}>
          <Match when={state() === "saved"}>
            <CheckIcon />
          </Match>
          <Match when={state() === "queued"}>
            <LockIcon />
          </Match>
        </Switch>
      </span>
      <span class="pw-saved-text">
        <Switch fallback="Saving…">
          <Match when={state() === "saved"}>
            Saved for <span class="pw-host">{props.site}</span>
          </Match>
          <Match when={state() === "queued"}>
            Saved for <span class="pw-host">{props.site}</span>
            <span class="pw-saved-sub">Encrypted until you unlock saved passwords; it can be filled after that.</span>
          </Match>
        </Switch>
      </span>
    </div>
  );
}
