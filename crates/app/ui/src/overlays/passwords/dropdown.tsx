// The login dropdown: the saved user names of the site under the page's field it fills.
// While the saved passwords are locked it may show user-name hints instead
// (`joh•••••@gmail.com`, when the user turned them on): choosing one unlocks, then fills
// that login.
//
// The browser takes a choice only once the rows have been on screen for a moment (see
// `ARMING_MS` in shell/passwords/), so that a page cannot open the dropdown under a
// click it lured the user into. Until then the rows are drawn dimmed, and a click that
// comes too early visibly does not take.

import { createEffect, createMemo, createSignal, Index, Match, on, onCleanup, Show, Switch } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import { KeyIcon, LockIcon, UserIcon } from "../../components/icons";
import { showSettingsCategory } from "../../settings/view";
import { current, visible } from "../../layout/surface";
import { act } from "./state";

/** Extra time the rows stay dimmed after the browser arms them, in ms: the browser
 * counts from when it moved the surface onto the window, a frame or two after this page
 * learns of it, and the rows must never look ready before they are. */
const ARMING_MARGIN_MS = 80;

export function DropdownBody(props: { token: number; body: Extract<UiCard, { card: "dropdown" }> }) {
  const [arming, setArming] = createSignal(true);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  // From when it is on screen, and again whenever the rows are shown anew (not when it
  // is only placed again).
  const epoch = createMemo(() => props.body.epoch);
  const onScreen = createMemo(() => visible() && current()?.token === props.token);
  createEffect(
    on([epoch, onScreen], ([, shown]) => {
      clearTimeout(timer);
      setArming(true);
      if (shown) timer = setTimeout(() => setArming(false), Number(props.body.arming_ms) + ARMING_MARGIN_MS);
    }),
  );
  const manage = () => props.body.rows.some((r) => r.kind !== "generate");
  // Plugins whose content scripts run on this site can read what is filled; a login is
  // then filled only when chosen a second time.
  const readers = () => {
    const names = props.body.readers;
    if (names.length === 0) return undefined;
    const list = names.length === 1 ? names[0] : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
    return `${list} ${names.length === 1 ? "runs" : "run"} on this site and can read what is filled.`;
  };
  return (
    <>
      <Show when={readers()}>
        <p class="login-readers" role="note">
          {readers()}
          <Show when={props.body.confirm !== null}> Choose the login again to fill it.</Show>
        </p>
      </Show>
      <div class="login-rows" classList={{ arming: arming() }} role="listbox" aria-label={`Saved logins for ${props.body.site}`}>
        <Index each={props.body.rows}>
          {(row, i) => (
            <button
              class="login-row"
              classList={{
                highlighted: props.body.highlight === i,
                action: row().kind !== "login" && row().kind !== "hint",
                hint: row().kind === "hint",
                confirming: props.body.confirm === i,
              }}
              title={row().kind === "hint" ? "Unlock saved passwords to fill this login" : undefined}
              role="option"
              aria-selected={props.body.highlight === i}
              // A press must not take the focus from the page's field.
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => act(props.token, { do: "fill", row: i })}
            >
              <span class="login-row-icon">
                {/* A saved login is an account; the actions say what they do. */}
                <Switch fallback={<UserIcon size={15} />}>
                  <Match when={row().kind === "unlock"}>
                    <LockIcon />
                  </Match>
                  <Match when={row().kind === "generate"}>
                    <KeyIcon size={15} />
                  </Match>
                </Switch>
              </span>
              <span class="login-row-label">{row().label}</span>
              <Show when={row().kind === "hint"}>
                <span class="login-row-lock" aria-label="Locked">
                  <LockIcon />
                </span>
              </Show>
            </button>
          )}
        </Index>
      </div>
      <Show when={manage()}>
        <div class="login-foot">
          <button
            class="login-manage"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              act(props.token, { do: "cancel" });
              showSettingsCategory("passwords");
            }}
          >
            Manage passwords…
          </button>
        </div>
      </Show>
    </>
  );
}
