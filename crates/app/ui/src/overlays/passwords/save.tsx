// The card that offers to save (or update) a password the user just used. The user
// name can be corrected before saving; "Never for this site" waits behind the "more"
// button, away from the two answers people give. While the saved passwords are locked
// (and saving while locked is on), the card says that the login is kept encrypted and
// can be filled only after the next unlock.

import { createSignal, onCleanup, Show } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import { KeyIcon, LockIcon, MoreIcon } from "../../components/icons";
import { act } from "./state";

export function SaveBody(props: { token: number; body: Extract<UiCard, { card: "save" }> }) {
  let user!: HTMLInputElement;
  const [more, setMore] = createSignal(false);
  const save = () => act(props.token, { do: "save", username: user.value });
  // A press anywhere else in the card closes the little menu.
  const onDown = (e: PointerEvent) => {
    if (more() && !(e.target as Element | null)?.closest?.(".pw-more")) setMore(false);
  };
  const doc = () => user?.ownerDocument;
  queueMicrotask(() => doc()?.addEventListener("pointerdown", onDown, true));
  onCleanup(() => doc()?.removeEventListener("pointerdown", onDown, true));
  return (
    <>
      <header class="pw-head">
        <span class="pw-badge">
          <KeyIcon size={16} />
        </span>
        <h2 class="pw-title">
          {props.body.update ? "Update the password for " : "Save password for "}
          <span class="pw-host">{props.body.site}</span>?
        </h2>
      </header>
      <label class="pw-field">
        <span>User name</span>
        <input
          ref={user}
          value={props.body.username}
          placeholder="None"
          autocomplete="off"
          spellcheck={false}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              save();
            }
          }}
        />
      </label>
      <Show when={props.body.locked}>
        <p class="pw-locked-note">
          <span class="pw-locked-icon">
            <LockIcon />
          </span>
          <span>Saved passwords are locked. This login is kept encrypted and can be filled after you unlock them.</span>
        </p>
      </Show>
      <footer class="pw-foot">
        <div class="pw-more">
          <button
            class="icon"
            classList={{ open: more() }}
            title="More"
            aria-label="More"
            aria-haspopup="menu"
            aria-expanded={more()}
            onClick={() => setMore(!more())}
          >
            <MoreIcon />
          </button>
          <Show when={more()}>
            <div class="pw-menu" role="menu">
              <button class="pw-menu-item" role="menuitem" onClick={() => act(props.token, { do: "never" })}>
                Never for this site
              </button>
            </div>
          </Show>
        </div>
        <div class="card-actions">
          <button class="button" onClick={() => act(props.token, { do: "not_now" })}>
            Not now
          </button>
          <button class="button primary" onClick={save}>
            {props.body.update ? "Update" : "Save"}
          </button>
        </div>
      </footer>
    </>
  );
}
