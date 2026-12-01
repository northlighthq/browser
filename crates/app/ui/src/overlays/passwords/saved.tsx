// What the save card turns into once the user saved: a short confirmation that the
// browser closes after a moment, or why the password was not saved. A login saved while
// the saved passwords are locked says when it can be filled.

import { Match, Show, Switch } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import { CheckIcon, KeyIcon, LockIcon } from "../../components/icons";
import { act } from "./state";

export function SavedBody(props: { token: number; body: Extract<UiCard, { card: "saved" }> }) {
  const state = () => props.body.state;
  return (
    <div class="pw-saved" classList={{ failed: state() === "failed" }} aria-live="polite">
      <span class="pw-saved-icon" classList={{ done: state() === "saved", queued: state() === "queued" }}>
        <Switch fallback={<span class="vault-spinner small" aria-hidden="true" />}>
          <Match when={state() === "saved"}>
            <CheckIcon />
          </Match>
          <Match when={state() === "queued"}>
            <LockIcon />
          </Match>
          <Match when={state() === "failed"}>
            <KeyIcon size={15} />
          </Match>
        </Switch>
      </span>
      <span class="pw-saved-text">
        <Switch fallback="Saving…">
          <Match when={state() === "saved"}>
            Saved for <span class="pw-host">{props.body.site}</span>
          </Match>
          <Match when={state() === "queued"}>
            Saved for <span class="pw-host">{props.body.site}</span>
            <span class="pw-saved-sub">Encrypted until you unlock saved passwords; it can be filled after that.</span>
          </Match>
          <Match when={state() === "failed"}>{props.body.error}</Match>
        </Switch>
      </span>
      <Show when={state() === "failed"}>
        <button class="button small" onClick={() => act(props.token, { do: "cancel" })}>
          Close
        </button>
      </Show>
    </div>
  );
}
