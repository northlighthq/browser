// What the save card turns into once the user saved: a short confirmation that the
// browser closes after a moment, or why the password was not saved. A login saved while
// the saved passwords are locked says when it can be filled. Each is a sheet like the
// others: a symbol and a title naming the site, a sentence under them.

import { Match, Show, Switch } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import { CheckIcon, LockIcon, WarningIcon } from "../../components/icons";
import { NoticeHead as SheetHead } from "../../notices/card";
import { act } from "./state";

/** The browser's reason, which starts in lower case, as a sentence. */
const sentence = (text: string) => (text ? text.charAt(0).toUpperCase() + text.slice(1) + (/[.!?]$/.test(text) ? "" : ".") : text);

type Saved = Extract<UiCard, { card: "saved" }>;

const TITLES: Record<Saved["state"], string> = {
  saving: "Saving password",
  saved: "Password saved",
  queued: "Password saved",
  failed: "Password not saved",
};

export function SavedBody(props: { token: number; body: Saved }) {
  const state = () => props.body.state;
  return (
    <div class="pw-saved" aria-live="polite">
      <SheetHead
        icon={
          <span class="pw-saved-icon" classList={{ done: state() === "saved" || state() === "queued" }}>
            <Switch fallback={<span class="vault-spinner small" aria-hidden="true" />}>
              <Match when={state() === "saved"}>
                <CheckIcon />
              </Match>
              <Match when={state() === "queued"}>
                <LockIcon />
              </Match>
              <Match when={state() === "failed"}>
                <WarningIcon size={17} />
              </Match>
            </Switch>
          </span>
        }
        title={TITLES[state()]}
        sub={props.body.site}
      />
      <p class="pw-saved-text">
        <Switch>
          <Match when={state() === "saving"}>It is encrypted before it is written to disk.</Match>
          <Match when={state() === "saved"}>It is offered the next time you sign in to this site.</Match>
          <Match when={state() === "queued"}>Encrypted until you unlock saved passwords; it can be filled after that.</Match>
          <Match when={state() === "failed"}>{sentence(props.body.error ?? "")}</Match>
        </Switch>
      </p>
      <Show when={state() === "failed"}>
        <div class="card-actions">
          <button class="button" onClick={() => act(props.token, { do: "cancel" })}>
            Close
          </button>
        </div>
      </Show>
    </div>
  );
}
