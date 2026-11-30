// The card that offers to save (or update) a password the user just used.

import type { UiCard } from "../bindings/UiCard";
import { KeyIcon } from "../icons";
import { act } from "./state";

export function SaveBody(props: { token: number; body: Extract<UiCard, { card: "save" }> }) {
  return (
    <>
      <header class="card-head">
        <span class="card-badge vault-badge">
          <KeyIcon size={17} />
        </span>
        <div class="card-title">
          <h2>{props.body.update ? "Update the saved password?" : "Save password?"}</h2>
          <p class="card-site">{props.body.site}</p>
        </div>
      </header>
      <p class="save-user">
        <span class="save-user-label">User name</span>
        <span class="save-user-name">{props.body.username || "(none)"}</span>
      </p>
      <footer class="card-foot">
        <button class="button subtle" onClick={() => act(props.token, { do: "never" })}>
          Never for this site
        </button>
        <div class="card-actions">
          <button class="button" onClick={() => act(props.token, { do: "not_now" })}>
            Not now
          </button>
          <button class="button primary" onClick={() => act(props.token, { do: "save" })}>
            {props.body.update ? "Update" : "Save"}
          </button>
        </div>
      </footer>
    </>
  );
}
