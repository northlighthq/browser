// The login dropdown: a short list of saved logins under the page's field it fills.

import { For, Match, Show, Switch } from "solid-js";
import type { UiCard } from "../bindings/UiCard";
import { KeyIcon, LockIcon, SparkleIcon } from "../icons";
import { act } from "./state";

export function DropdownBody(props: { token: number; body: Extract<UiCard, { card: "dropdown" }> }) {
  return (
    <div class="login-rows" role="listbox" aria-label={`Saved logins for ${props.body.site}`}>
      <For each={props.body.rows}>
        {(row, i) => (
          <button
            class="login-row"
            classList={{ highlighted: props.body.highlight === i() }}
            role="option"
            aria-selected={props.body.highlight === i()}
            // A press must not take the focus from the page's field.
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => act(props.token, { do: "fill", row: i() })}
          >
            <span class="login-row-icon">
              <Switch fallback={<KeyIcon size={15} />}>
                <Match when={row.kind === "unlock"}>
                  <LockIcon />
                </Match>
                <Match when={row.kind === "generate"}>
                  <SparkleIcon size={15} />
                </Match>
              </Switch>
            </span>
            <span class="login-row-text">
              <span class="login-row-label">{row.label}</span>
              <Show when={row.kind === "login"}>
                <span class="login-row-note">{props.body.site}</span>
              </Show>
            </span>
          </button>
        )}
      </For>
    </div>
  );
}
