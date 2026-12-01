// The vault card: unlocking, creating and changing keyrings, step by step.

import { createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import type { UiCard } from "../bindings/UiCard";
import { ChipIcon, CodeSheetIcon, LockIcon, TokenIcon } from "../icons";
import { act } from "./state";
import { CREATE_NOTES, METHOD_LABELS } from "./methods";
import { AccessBody } from "./access";

/** A secret field: read once on submit, then cleared. */
function SecretInput(props: { label: string; code?: boolean; autofocus?: boolean; ref: (el: HTMLInputElement) => void; onEnter: () => void }) {
  let el!: HTMLInputElement;
  onMount(() => {
    props.ref(el);
    if (props.autofocus) queueMicrotask(() => el.focus({ preventScroll: true }));
  });
  return (
    <label class="vault-field">
      <span>{props.label}</span>
      <input
        ref={el}
        type={props.code ? "text" : "password"}
        classList={{ code: !!props.code }}
        autocomplete="off"
        spellcheck={false}
        placeholder={props.code ? "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX" : ""}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            props.onEnter();
          }
        }}
      />
    </label>
  );
}

export function VaultBody(props: { token: number; body: Extract<UiCard, { card: "vault" }> }) {
  const b = () => props.body;
  const [mismatch, setMismatch] = createSignal(false);
  let first: HTMLInputElement | undefined;
  let second: HTMLInputElement | undefined;
  const clear = () => {
    if (first) first.value = "";
    if (second) second.value = "";
  };
  const submit = (twice: boolean) => {
    if (!first) return;
    if (first.value === "") return first.focus();
    if (twice && first.value !== second?.value) {
      setMismatch(true);
      clear();
      return first.focus();
    }
    setMismatch(false);
    const text = first.value;
    clear();
    act(props.token, { do: "secret", text });
  };
  onCleanup(clear);
  const step = () => b().step;
  const secretStep = () => {
    const s = step();
    return s.step === "secret" ? s : null;
  };
  const pinStep = () => {
    const s = step();
    return s.step === "pin" ? s : null;
  };
  const codeStep = () => {
    const s = step();
    return s.step === "code" ? s : null;
  };
  const accessStep = () => {
    const s = step();
    return s.step === "access" ? s : null;
  };
  const creating = () => b().title.startsWith("Choose");
  return (
    <>
      <header class="card-head">
        <span class="card-badge vault-badge">
          <Switch fallback={<LockIcon />}>
            <Match when={step().step === "touch" || step().step === "connect"}>
              <TokenIcon size={18} />
            </Match>
            <Match when={step().step === "code"}>
              <CodeSheetIcon size={18} />
            </Match>
            <Match when={accessStep()}>
              <ChipIcon size={18} />
            </Match>
          </Switch>
        </span>
        <div class="card-title">
          <h2>{b().title}</h2>
          <p class="card-site">{b().subject}</p>
        </div>
      </header>
      <Switch>
        <Match when={step().step === "choose"}>
          <div class="vault-methods" role="list">
            <For each={b().methods}>
              {(method) => (
                <button class="vault-method" role="listitem" onClick={() => act(props.token, { do: "method", method })}>
                  <span class="vault-method-icon">{METHOD_LABELS[method].icon()}</span>
                  <span class="vault-method-text">
                    <span class="vault-method-label">{METHOD_LABELS[method].label}</span>
                    <span class="vault-method-note">{creating() ? CREATE_NOTES[method] : METHOD_LABELS[method].note}</span>
                  </span>
                </button>
              )}
            </For>
          </div>
        </Match>
        <Match when={secretStep()}>
          {(st) => {
            const code = () => st().method === "recovery_code";
            return (
              <form class="vault-form" onSubmit={(e) => (e.preventDefault(), submit(st().new))}>
                <SecretInput
                  label={code() ? "Recovery code" : st().new ? "New password" : "Password"}
                  code={code()}
                  autofocus
                  ref={(el) => (first = el)}
                  onEnter={() => (st().new ? second?.focus() : submit(false))}
                />
                <Show when={st().new}>
                  <SecretInput label="Repeat it" ref={(el) => (second = el)} onEnter={() => submit(true)} />
                </Show>
                <Show when={mismatch() || b().error}>
                  <p class="vault-error" role="alert">
                    {mismatch() ? "The two passwords differ." : b().error}
                  </p>
                </Show>
                <Show when={!st().new && b().methods.length > 1}>
                  <button
                    type="button"
                    class="vault-switch"
                    onClick={() => {
                      clear();
                      const other = code() ? "password" : b().methods.includes("recovery_code") ? "recovery_code" : null;
                      if (other) act(props.token, { do: "method", method: other });
                    }}
                  >
                    {code() ? "Use the password instead" : "Use a recovery code instead"}
                  </button>
                </Show>
              </form>
            );
          }}
        </Match>
        <Match when={pinStep()}>
          {(st) => {
            const fresh = () => st().kind === "new_tpm";
            return (
              <form class="vault-form" onSubmit={(e) => (e.preventDefault(), submit(fresh()))}>
                <SecretInput
                  label={st().kind === "security_key" ? "Security key PIN" : fresh() ? "New PIN for this computer's TPM" : "PIN for this computer's TPM"}
                  autofocus
                  ref={(el) => (first = el)}
                  onEnter={() => (fresh() ? second?.focus() : submit(false))}
                />
                <Show when={fresh()}>
                  <SecretInput label="Repeat it" ref={(el) => (second = el)} onEnter={() => submit(true)} />
                </Show>
                <Show when={st().retries_left !== null}>
                  <p class="vault-hint" classList={{ warn: (st().retries_left ?? 9) <= 3 }}>
                    {st().retries_left === 1 ? "1 try left" : `${st().retries_left} tries left`}
                    {st().kind === "tpm" ? " before the TPM locks for a while" : ""}
                  </p>
                </Show>
                <Show when={mismatch() || b().error}>
                  <p class="vault-error" role="alert">
                    {mismatch() ? "The two PINs differ." : b().error}
                  </p>
                </Show>
              </form>
            );
          }}
        </Match>
        <Match when={step().step === "touch"}>
          <div class="vault-wait">
            <span class="vault-pulse" aria-hidden="true">
              <TokenIcon size={26} />
            </span>
            <p>Touch your security key</p>
          </div>
        </Match>
        <Match when={step().step === "connect"}>
          <div class="vault-wait">
            <span class="vault-pulse idle" aria-hidden="true">
              <TokenIcon size={26} />
            </span>
            <p>Connect your security key</p>
          </div>
        </Match>
        <Match when={step().step === "working"}>
          <div class="vault-wait">
            <span class="vault-spinner" aria-hidden="true" />
            <p>Working…</p>
          </div>
        </Match>
        <Match when={accessStep()}>{(st) => <AccessBody token={props.token} step={st()} />}</Match>
        <Match when={codeStep()}>
          {(st) => (
            <div class="vault-code">
              <p class="vault-code-text" aria-label="Recovery code">
                {st().code}
              </p>
              <p class="card-note warn">
                Write it down and keep it somewhere safe. It is shown only this once, and it opens the keyring on its own: anyone who has it and a copy of your profile can read what the keyring protects.
              </p>
            </div>
          )}
        </Match>
      </Switch>
      <Show when={b().no_pin && (step().step === "touch" || step().step === "working")}>
        <p class="card-note warn">This key has no PIN: the key alone, with a touch, will open the keyring. Set a PIN on the key for more protection.</p>
      </Show>
      <Show when={b().error && !secretStep() && !pinStep()}>
        <p class="vault-error" role="alert">
          {b().error}
        </p>
      </Show>
      <footer class="card-foot">
        <div class="card-actions">
          <Switch>
            <Match when={step().step === "code"}>
              <button class="button primary" onClick={() => act(props.token, { do: "continue" })}>
                I saved it
              </button>
            </Match>
            <Match when={accessStep()}>
              {(st) => (
                <>
                  <Show when={b().methods.length > 1 && st().state !== "granting"}>
                    <button class="button" onClick={() => act(props.token, { do: "back" })}>
                      Back
                    </button>
                  </Show>
                  <Show
                    when={st().state === "missing" && st().can_grant}
                    fallback={
                      <button class="button" classList={{ primary: st().state === "granted" }} onClick={() => act(props.token, { do: "cancel" })}>
                        {st().state === "granting" ? "Cancel" : st().state === "granted" ? "Done" : "Close"}
                      </button>
                    }
                  >
                    <button class="button" onClick={() => act(props.token, { do: "cancel" })}>
                      Cancel
                    </button>
                    <button class="button primary" onClick={() => act(props.token, { do: "grant_access" })}>
                      {st().way === "terminal" ? "Open a terminal" : "Grant access"}
                    </button>
                  </Show>
                </>
              )}
            </Match>
            <Match when={step().step === "failed"}>
              <Show when={b().methods.length > 1}>
                <button class="button" onClick={() => act(props.token, { do: "back" })}>
                  Back
                </button>
              </Show>
              <button class="button" onClick={() => act(props.token, { do: "cancel" })}>
                Close
              </button>
            </Match>
            <Match when={true}>
              <button class="button" onClick={() => (clear(), act(props.token, { do: "cancel" }))}>
                Cancel
              </button>
              <Show when={step().step === "secret" || step().step === "pin"}>
                <button
                  class="button primary"
                  onClick={() => {
                    const st = step();
                    const twice = (st.step === "secret" && st.new) || (st.step === "pin" && st.kind === "new_tpm");
                    submit(twice);
                  }}
                >
                  {creating() || secretStep()?.new ? "Continue" : "Unlock"}
                </button>
              </Show>
            </Match>
          </Switch>
        </div>
      </footer>
    </>
  );
}
