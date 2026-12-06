// The steps of a flow in the settings (importing from a browser, restoring a backup):
// where the user is, what is done and what comes next, in one line over the flow.

import { For } from "solid-js";
import { CheckIcon } from "../components/icons";

/**
 * Steps `steps`, the one at `at` current and those before it done. `busy` marks the
 * current step as working (its number is replaced by a pulse); a flow reports only what
 * the browser says it is doing, never a made-up percentage.
 */
export function Steps(props: { steps: readonly string[]; at: number; busy?: boolean; label: string }) {
  return (
    <ol class="flow-steps" aria-label={props.label}>
      <For each={props.steps}>
        {(step, i) => (
          <li
            class="flow-step"
            classList={{ done: i() < props.at, current: i() === props.at, busy: i() === props.at && !!props.busy }}
            aria-current={i() === props.at ? "step" : undefined}
          >
            <span class="flow-step-mark" aria-hidden="true">
              {i() < props.at ? <CheckIcon /> : i() + 1}
            </span>
            <span class="flow-step-label">{step}</span>
          </li>
        )}
      </For>
    </ol>
  );
}
