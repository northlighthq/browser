// The vault card: unlocking, creating and changing keyrings, step by step.
//
// A typed password stays in its field while the browser checks it, so that a wrong one
// can be corrected (it is selected, not cleared); the field is cleared when the card
// moves on or closes. Two new passwords that differ clear only the second field.

import { createEffect, createSignal, For, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import { CheckIcon, CopyIcon, TokenIcon } from "../../components/icons";
import { act } from "./state";
import { CREATE_NOTES, METHOD_LABELS } from "./methods";
import { AccessBody } from "./access";

export type Vault = Extract<UiCard, { card: "vault" }>;
type SecretStep = Extract<Vault["step"], { step: "secret" }>;
type PinStep = Extract<Vault["step"], { step: "pin" }>;

/** How long "I wrote it down" waits before it can be pressed without a copy, in ms. */
const CODE_READ_MS = 3000;

/**
 * A secret field: read on submit, cleared when the card moves on. A `bare` field shows
 * its label as the placeholder (the card's title already says what it is for).
 */
function SecretInput(props: {
  label: string;
  bare?: boolean;
  code?: boolean;
  disabled?: boolean;
  invalid?: boolean;
  ref: (el: HTMLInputElement) => void;
  onEnter: () => void;
  onInput?: (el: HTMLInputElement) => void;
}) {
  let el!: HTMLInputElement;
  onMount(() => props.ref(el));
  return (
    <label class="vault-field">
      <Show when={!props.bare}>
        <span>{props.label}</span>
      </Show>
      <input
        ref={el}
        type={props.code ? "text" : "password"}
        classList={{ code: !!props.code, invalid: !!props.invalid }}
        autocomplete="off"
        spellcheck={false}
        disabled={props.disabled}
        aria-invalid={props.invalid}
        aria-label={props.bare ? props.label : undefined}
        placeholder={props.code ? "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX" : props.bare ? props.label : ""}
        onInput={() => props.onInput?.(el)}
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

/** A rough word on a new password's strength, from its length and kinds of characters. */
function strength(text: string): { label: string; level: 0 | 1 | 2 } | null {
  if (text === "") return null;
  const kinds = [/[a-z]/, /[A-Z]/, /[0-9]/, /[^a-zA-Z0-9]/].filter((r) => r.test(text)).length;
  if (text.length < 8) return { label: "Too short", level: 0 };
  if (text.length >= 16 || (text.length >= 12 && kinds >= 2)) return { label: "Strong", level: 2 };
  return { label: "Could be longer", level: 1 };
}

/** Seconds left of a wait the browser sent `ms` long, counting down while shown. */
function useCountdown(ms: () => number | null) {
  const [left, setLeft] = createSignal(0);
  let timer: ReturnType<typeof setInterval> | undefined;
  createEffect(() => {
    const wait = ms();
    clearInterval(timer);
    if (!wait) return setLeft(0);
    const until = Date.now() + wait;
    const tick = () => {
      const s = Math.max(0, Math.ceil((until - Date.now()) / 1000));
      setLeft(s);
      if (s === 0) clearInterval(timer);
    };
    tick();
    timer = setInterval(tick, 250);
  });
  onCleanup(() => clearInterval(timer));
  return left;
}

/** The recovery code, shown once, with a copy button. */
function CodeStep(props: { token: number; code: string; passwords: boolean; sync: boolean; onReady: () => void }) {
  const [copied, setCopied] = createSignal(false);
  const timer = setTimeout(props.onReady, CODE_READ_MS);
  onCleanup(() => clearTimeout(timer));
  return (
    <div class="vault-code">
      <div class="vault-code-box">
        <p class="vault-code-text" aria-label="Recovery code">
          {props.code}
        </p>
        <button
          class="button small vault-copy"
          classList={{ done: copied() }}
          onClick={() => {
            // The browser copies the code it holds and clears the clipboard later.
            act(props.token, { do: "copy_code" });
            setCopied(true);
            props.onReady();
          }}
        >
          <Show when={copied()} fallback={<CopyIcon />}>
            <CheckIcon />
          </Show>
          {copied() ? "Copied" : "Copy"}
        </button>
      </div>
      <p class="card-note">
        {props.sync
          ? "Your other devices join sync with this code, and it is the only way back in if you lose this device. Anyone with it and access to your storage can read what syncs."
          : props.passwords
            ? "If you forget your password, this code is the only way back in. Anyone with it and a copy of your profile can open your saved passwords."
            : "If you lose the other ways to unlock, this code is the only way back in. Anyone with it and a copy of your profile can open the keyring."}
      </p>
      <Show when={copied()}>
        <p class="vault-hint">Cleared from the clipboard in 30 seconds. A clipboard manager may keep its own copy.</p>
      </Show>
    </div>
  );
}

export function VaultBody(props: { token: number; body: Vault }) {
  const b = () => props.body;
  const step = () => b().step;
  const [mismatch, setMismatch] = createSignal(false);
  const [hint, setHint] = createSignal<ReturnType<typeof strength>>(null);
  const [shake, setShake] = createSignal(0);
  const [codeReady, setCodeReady] = createSignal(false);
  const waiting = useCountdown(() => b().wait_ms);
  let first: HTMLInputElement | undefined;
  let second: HTMLInputElement | undefined;
  // A secret was sent and its answer has not come yet.
  let submitted = false;
  const clear = () => {
    if (first) first.value = "";
    if (second) second.value = "";
    setHint(null);
  };
  onCleanup(clear);

  // The form stays while its secret is checked (step "working"), so a wrong one can be
  // corrected in place.
  const [form, setForm] = createSignal<SecretStep | PinStep | null>(null);
  createEffect(() => {
    const s = step();
    if (s.step === "secret" || s.step === "pin") setForm(s);
    else if (s.step !== "working") setForm(null);
  });
  const busy = () => step().step === "working";
  const secretForm = () => {
    const f = form();
    return f?.step === "secret" ? f : null;
  };
  const pinForm = () => {
    const f = form();
    return f?.step === "pin" ? f : null;
  };
  const twice = () => {
    const f = form();
    return (f?.step === "secret" && f.new) || (f?.step === "pin" && f.kind === "new_tpm");
  };

  const submit = () => {
    if (!first || busy() || waiting() > 0) return;
    if (first.value === "") return first.focus();
    if (twice()) {
      if (second && second.value === "") return second.focus();
      if (first.value !== second?.value) {
        setMismatch(true);
        if (second) {
          second.value = "";
          second.focus();
        }
        return;
      }
    }
    setMismatch(false);
    submitted = true;
    act(props.token, { do: "secret", text: first.value });
  };

  // A wrong secret: the card shakes, and what was typed is selected to be typed over.
  createEffect(
    on(
      () => [step().step, b().error] as const,
      ([now, error]) => {
        if (now === "working") return;
        if (submitted && (now === "secret" || now === "pin") && error) {
          setShake((n) => n + 1);
          queueMicrotask(() => {
            first?.focus({ preventScroll: true });
            first?.select();
          });
        }
        submitted = false;
      },
      { defer: true },
    ),
  );

  // Unlocking with a password or a recovery code: the other of the two, if the keyring
  // has it.
  const switchTo = () => {
    const f = secretForm();
    if (!f || f.new || b().methods.length < 2) return null;
    if (f.method === "recovery_code") return { method: "password" as const, label: "Use the password instead" };
    return b().methods.includes("recovery_code") ? { method: "recovery_code" as const, label: "Use a recovery code instead" } : null;
  };
  const accessStep = () => {
    const s = step();
    return s.step === "access" ? s : null;
  };
  const codeStep = () => {
    const s = step();
    return s.step === "code" ? s : null;
  };
  const primaryLabel = () => (b().creating || secretForm()?.new || pinForm()?.kind === "new_tpm" ? "Continue" : "Unlock");

  return (
    <>
      <header class="pw-head">
        <div class="pw-heading">
          <h2 class="pw-title">{b().title}</h2>
          <Show when={b().subject}>
            <p class="pw-subject">{b().subject}</p>
          </Show>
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
                    <span class="vault-method-note">{b().creating ? CREATE_NOTES[method] : METHOD_LABELS[method].note}</span>
                  </span>
                </button>
              )}
            </For>
          </div>
        </Match>
        <Match when={secretForm()}>
          {(st) => {
            const code = () => st().method === "recovery_code";
            return (
              <form class="vault-form" classList={{ shake: shake() % 2 === 1, shake2: shake() > 0 && shake() % 2 === 0 }} onSubmit={(e) => (e.preventDefault(), submit())}>
                <div class="vault-group">
                  <SecretInput
                    label={code() ? "Recovery code" : st().new ? "New password" : "Password"}
                    bare={!st().new}
                    code={code()}
                    disabled={busy()}
                    invalid={!!b().error && !busy()}
                    ref={(el) => (first = el)}
                    onEnter={() => (st().new ? second?.focus() : submit())}
                    onInput={(el) => st().new && setHint(strength(el.value))}
                  />
                  <Show when={st().new && hint()}>
                    {(h) => (
                      <p class="vault-strength" data-level={h().level}>
                        <span class="vault-meter" aria-hidden="true">
                          <i />
                          <i />
                          <i />
                        </span>
                        {h().label}
                      </p>
                    )}
                  </Show>
                </div>
                <Show when={st().new}>
                  <div class="vault-group">
                    <SecretInput
                      label="Type it again"
                      disabled={busy()}
                      invalid={mismatch()}
                      ref={(el) => (second = el)}
                      onEnter={submit}
                      onInput={() => mismatch() && setMismatch(false)}
                    />
                    <Show when={mismatch()}>
                      <p class="vault-error" role="alert">
                        Does not match the first one
                      </p>
                    </Show>
                  </div>
                </Show>
                <Show when={b().error && !busy()}>
                  <p class="vault-error" role="alert">
                    {b().error}
                    <Show when={b().wait_ms}>{waiting() > 0 ? ` Try again in ${waiting()} s.` : " Try again."}</Show>
                  </p>
                </Show>
                <Show when={st().new && b().creating && b().methods.length > 1}>
                  <button
                    type="button"
                    class="vault-switch"
                    disabled={busy()}
                    onClick={() => {
                      clear();
                      act(props.token, { do: "back" });
                    }}
                  >
                    Use a security key or this computer instead
                  </button>
                </Show>
              </form>
            );
          }}
        </Match>
        <Match when={pinForm()}>
          {(st) => {
            const fresh = () => st().kind === "new_tpm";
            return (
              <form class="vault-form" classList={{ shake: shake() % 2 === 1, shake2: shake() > 0 && shake() % 2 === 0 }} onSubmit={(e) => (e.preventDefault(), submit())}>
                <SecretInput
                  label={st().kind === "security_key" ? "Security key PIN" : fresh() ? "New PIN for this computer's TPM" : "PIN for this computer's TPM"}
                  disabled={busy()}
                  invalid={!!b().error && !busy()}
                  ref={(el) => (first = el)}
                  onEnter={() => (fresh() ? second?.focus() : submit())}
                />
                <Show when={fresh()}>
                  <SecretInput label="Type it again" disabled={busy()} invalid={mismatch()} ref={(el) => (second = el)} onEnter={submit} />
                </Show>
                <Show when={st().retries_left !== null}>
                  <p class="vault-hint" classList={{ warn: (st().retries_left ?? 9) <= 3 }}>
                    {st().retries_left === 1 ? "1 try left" : `${st().retries_left} tries left`}
                    {st().kind === "tpm" ? " before the TPM locks for a while" : ""}
                  </p>
                </Show>
                <Show when={(mismatch() || b().error) && !busy()}>
                  <p class="vault-error" role="alert">
                    {mismatch() ? "Does not match the first one" : b().error}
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
          {(st) => <CodeStep token={props.token} code={st().code} passwords={b().creating && b().method === "password"} sync={b().sync} onReady={() => setCodeReady(true)} />}
        </Match>
      </Switch>
      <Show when={b().no_pin && (step().step === "touch" || step().step === "working")}>
        <p class="card-note warn">This key has no PIN: the key alone, with a touch, will open the keyring. Set a PIN on the key for more protection.</p>
      </Show>
      <Show when={b().error && !form()}>
        <p class="vault-error" role="alert">
          {b().error}
        </p>
      </Show>
      <footer class="pw-foot">
        <Show when={switchTo()}>
          {(other) => (
            <button
              type="button"
              class="vault-switch"
              disabled={busy()}
              onClick={() => {
                clear();
                act(props.token, { do: "method", method: other().method });
              }}
            >
              {other().label}
            </button>
          )}
        </Show>
        <div class="card-actions">
          <Switch>
            <Match when={codeStep()}>
              <button class="button primary" disabled={!codeReady()} onClick={() => act(props.token, { do: "continue" })}>
                I wrote it down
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
              <Show when={form()}>
                <button class="button primary" classList={{ busy: busy() }} disabled={busy() || waiting() > 0} onClick={submit}>
                  <span class="button-label">{primaryLabel()}</span>
                  <Show when={busy()}>
                    <span class="vault-spinner small" aria-hidden="true" />
                  </Show>
                </button>
              </Show>
            </Match>
          </Switch>
        </div>
      </footer>
    </>
  );
}

