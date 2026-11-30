// Saved passwords and keyrings: the cards and the login dropdown drawn on the surface
// over the window, and the "Passwords & keys" settings.
//
// The browser decides everything; this page draws what it is sent (`UiPasswordCard`,
// `UiPasswords` in the state) and reports clicks and typed text. Secrets:
// - A password, PIN or recovery code typed here is sent once (`secret` action) and the
//   field is cleared at once; no copy is kept in a signal or a variable. While the user
//   types, the text is in this renderer's memory, which nothing can zero.
// - A saved password never comes here to be filled: the browser sends it straight to the
//   page's renderer. Only "Reveal" (shown for a while, then dropped) and "Copy" bring
//   one here, after a fresh unlock-method check.

import { createEffect, createSignal, For, type JSX, Match, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { CardAction } from "./bindings/CardAction";
import type { Command } from "./bindings/Command";
import type { Method } from "./bindings/Method";
import type { UiCard } from "./bindings/UiCard";
import type { UiKeyring } from "./bindings/UiKeyring";
import type { UiLogin } from "./bindings/UiLogin";
import type { UiPasswordCard } from "./bindings/UiPasswordCard";
import type { UiRevealed } from "./bindings/UiRevealed";
import { send } from "./bridge";
import { CheckIcon, ChipIcon, CodeSheetIcon, CopyIcon, EditIcon, EyeIcon, KeyIcon, LockIcon, PlusIcon, SparkleIcon, TokenIcon, TrashIcon } from "./icons";
import { registerCategory } from "./settings/registry";
import { ui } from "./store";
import { current, endSurface, visible } from "./surface";

declare global {
  // The open card's contents, for the end-to-end tests (never holds a saved password).
  var passwordCard: UiPasswordCard | undefined;
}

/** How long a card's closing animation runs, in ms; matches styles/passwords.css. */
const CLOSE_MS = 140;

type Card = { token: number; body: UiCard };

const [card, setCard] = createSignal<Card | null>(null);
const [closing, setClosing] = createSignal(false);

/** Takes in a card the browser sent; `body: null` closes it. */
export function onPasswordCard(message: UiPasswordCard) {
  const now = untrack(card);
  if (message.body === null) {
    globalThis.passwordCard = undefined;
    if (now?.token !== message.token) return;
    setClosing(true);
    setTimeout(() => {
      if (untrack(card)?.token === message.token && untrack(closing)) {
        setCard(null);
        setClosing(false);
        endSurface(message.token, true);
      }
    }, CLOSE_MS);
    return;
  }
  // A recovery code is not left where the tests (or anything else) can read it later.
  globalThis.passwordCard = message.body.card === "vault" && message.body.step.step === "code" ? undefined : message;
  if (now && now.token !== message.token) endSurface(now.token, false);
  setClosing(false);
  setCard({ token: message.token, body: message.body });
}

const act = (token: number, action: CardAction) => send({ cmd: "password_card", token, action });

export const METHOD_LABELS: Record<Method, { label: string; note: string; icon: () => JSX.Element }> = {
  password: { label: "Password", note: "Type the keyring's password", icon: () => <KeyIcon /> },
  recovery_code: { label: "Recovery code", note: "The code you saved when it was made", icon: () => <CodeSheetIcon /> },
  security_key: { label: "Security key", note: "Your FIDO2 key, with a touch", icon: () => <TokenIcon /> },
  tpm: { label: "This computer's TPM", note: "Unlocks only on this computer, with a PIN", icon: () => <ChipIcon /> },
};

const CREATE_NOTES: Record<Method, string> = {
  password: "A password only you know. Stronger when long.",
  recovery_code: "",
  security_key: "Needs the key and a touch. A recovery code is made too.",
  tpm: "Bound to this computer and a PIN. A recovery code is made too.",
};

type AccessStep = Extract<UiCard, { card: "vault" }>["step"] & { step: "access" };

/** How long "Copied" shows after the command was copied, in ms. */
const COPIED_MS = 1600;

/** The command that gives access to the TPM, to run in a terminal, with a copy button. */
function AccessCommand(props: { token: number; command: string }) {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  return (
    <div class="vault-command">
      <code>{props.command}</code>
      <button
        class="icon small"
        classList={{ done: copied() }}
        title="Copy the command"
        aria-label="Copy the command"
        onClick={() => {
          // The browser copies the command it holds; nothing is sent from here.
          act(props.token, { do: "copy_command" });
          setCopied(true);
          clearTimeout(timer);
          timer = setTimeout(() => setCopied(false), COPIED_MS);
        }}
      >
        <Show when={copied()} fallback={<CopyIcon />}>
          <CheckIcon />
        </Show>
      </button>
    </div>
  );
}

/**
 * Access to the TPM is missing: why, and how to get it. "Grant access" has the browser
 * ask the system (polkit), whose own dialog asks for an administrator's password; the
 * browser never asks for it.
 */
function AccessBody(props: { token: number; step: AccessStep }) {
  const st = () => props.step;
  const [shown, setShown] = createSignal(false);
  const note = () => {
    const n = st().note;
    return n ? n.charAt(0).toUpperCase() + n.slice(1) + "." : null;
  };
  return (
    <div class="vault-access" aria-live="polite">
      <Switch>
        <Match when={st().state === "missing"}>
          <p class="vault-access-lead">Your user cannot use the TPM yet</p>
          <p class="vault-access-text">
            The browser reaches the TPM through <code>/dev/tpmrm0</code>, which only members of the <code>tss</code> group may open.
          </p>
          <Show
            when={st().can_grant}
            fallback={
              <>
                <Show when={note()}>
                  <p class="vault-access-text">{note()}</p>
                </Show>
                <p class="vault-access-text">Run this in a terminal, then log out and back in:</p>
                <AccessCommand token={props.token} command={st().command} />
              </>
            }
          >
            <p class="card-note">Your system asks for an administrator's password in its own window and adds you to the group. The browser never sees the password. Log out and back in afterwards.</p>
            <Show
              when={shown()}
              fallback={
                <button type="button" class="vault-switch" onClick={() => setShown(true)}>
                  Show the command to run it yourself
                </button>
              }
            >
              <AccessCommand token={props.token} command={st().command} />
            </Show>
          </Show>
        </Match>
        <Match when={st().state === "granting"}>
          <div class="vault-wait">
            <span class="vault-pulse" aria-hidden="true">
              <ChipIcon size={24} />
            </span>
            <p>Waiting for your system's password dialog</p>
          </div>
        </Match>
        <Match when={st().state === "granted"}>
          <div class="vault-wait vault-granted">
            <span class="vault-done" aria-hidden="true">
              <CheckIcon />
            </span>
            <p>You are in the tss group now</p>
          </div>
          <p class="vault-access-text centered">The change reaches programs at your next login. Log out and back in, then choose this computer's TPM again.</p>
        </Match>
        <Match when={st().state === "relogin"}>
          <p class="vault-access-lead">Log out and back in to use the TPM</p>
          <p class="vault-access-text">
            You are in the <code>tss</code> group, but this session started before you joined it. A new login gives programs, the browser included, the group.
          </p>
        </Match>
        <Match when={st().state === "blocked"}>
          <p class="vault-access-lead">The TPM cannot be opened</p>
          <Show when={note()}>
            <p class="vault-access-text">{note()}</p>
          </Show>
        </Match>
      </Switch>
    </div>
  );
}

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

function VaultBody(props: { token: number; body: Extract<UiCard, { card: "vault" }> }) {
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
                      Grant access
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

function SaveBody(props: { token: number; body: Extract<UiCard, { card: "save" }> }) {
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

function DropdownBody(props: { token: number; body: Extract<UiCard, { card: "dropdown" }> }) {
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

const vaultOf = (b: UiCard) => (b.card === "vault" ? b : null);
const saveOf = (b: UiCard) => (b.card === "save" ? b : null);
const dropdownOf = (b: UiCard) => (b.card === "dropdown" ? b : null);

/** The open password card, drawn on the surface; mounted once in its document. */
export function PasswordLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window & typeof globalThis;
  let el: HTMLDivElement | undefined;
  let observer: ResizeObserver | undefined;
  let reported = "";
  const layout = () => {
    const c = untrack(card);
    if (!el || !c || untrack(closing)) return;
    const size: [number, number] = [el.offsetWidth, el.offsetHeight];
    const key = `${c.token}:${size.join("x")}`;
    if (key === reported) return;
    reported = key;
    send({ cmd: "layout_password_card", token: c.token, size });
  };
  createEffect(() => {
    const use = current();
    const c = card();
    if (!el || !use || !c || use.token !== c.token) return;
    const at = use.panels[0];
    if (!at) return;
    el.style.setProperty("--menu-x", `${at.x}px`);
    el.style.setProperty("--menu-y", `${at.y}px`);
  });
  // Cards take the keyboard; the dropdown leaves it in the page's field.
  createEffect(() => {
    const c = card();
    if (visible() && c && c.body.card !== "dropdown" && current()?.token === c.token) {
      // A text field or the main button; never a method row, which would look chosen.
      const field = el?.querySelector<HTMLElement>("input, .button.primary");
      (field ?? el)?.focus({ preventScroll: true });
    }
  });
  const onKey = (e: KeyboardEvent) => {
    const c = untrack(card);
    if (e.key === "Escape" && c && !untrack(closing) && c.body.card !== "dropdown") {
      e.preventDefault();
      e.stopPropagation();
      act(c.token, { do: c.body.card === "save" ? "not_now" : "cancel" });
    }
  };
  doc.addEventListener("keydown", onKey, true);
  onCleanup(() => doc.removeEventListener("keydown", onKey, true));

  const Body = (p: { c: Card }) => {
    onMount(() => {
      queueMicrotask(layout);
      observer = new win.ResizeObserver(layout);
      if (el) observer.observe(el);
    });
    onCleanup(() => observer?.disconnect());
    createEffect(() => {
      void p.c.body;
      queueMicrotask(layout);
    });
    const dropdown = () => p.c.body.card === "dropdown";
    // CSSOM properties are allowed by the page's Content-Security-Policy.
    createEffect(() => {
      const body = p.c.body;
      if (el && body.card === "dropdown") el.style.setProperty("--field-width", `${Math.max(240, body.field[2])}px`);
    });
    return (
      <div
        ref={el}
        class="password-card"
        classList={{
          dropdown: dropdown(),
          placed: current()?.token === p.c.token,
          closing: closing(),
        }}
        role={dropdown() ? "presentation" : "dialog"}
        tabindex="-1"
        aria-label={p.c.body.card === "save" ? "Save password" : p.c.body.card === "dropdown" ? "Saved logins" : "Key vault"}
      >
        <Switch>
          <Match when={vaultOf(p.c.body)}>{(b) => <VaultBody token={p.c.token} body={b()} />}</Match>
          <Match when={saveOf(p.c.body)}>{(b) => <SaveBody token={p.c.token} body={b()} />}</Match>
          <Match when={dropdownOf(p.c.body)}>{(b) => <DropdownBody token={p.c.token} body={b()} />}</Match>
        </Switch>
      </div>
    );
  };
  return (
    <div class="password-layer">
      <Show when={card()?.token} keyed>
        {(token) => <Show when={card()?.token === token && card()}>{(c) => <Body c={c()} />}</Show>}
      </Show>
    </div>
  );
}

// ------------------------------------------------------------------ reveal and clipboard

const [revealed, setRevealed] = createSignal<{ id: string; password: string } | null>(null);
let revealTimer: ReturnType<typeof setTimeout> | undefined;

/** Shows a saved password for a while (after a fresh unlock-method check). */
export function onRevealed(message: UiRevealed) {
  setRevealed({ id: message.id, password: message.password });
  clearTimeout(revealTimer);
  revealTimer = setTimeout(() => setRevealed(null), Number(message.hideAfterMs));
}

declare global {
  // Called by the browser process as a user gesture: puts a saved password the user
  // asked to copy on the clipboard, or clears it (empty text). Nothing is kept here.
  var copySecret: (text: string) => void;
  var __copyAccepted: boolean | undefined;
}
globalThis.copySecret = (text: string) => {
  const put = (e: ClipboardEvent) => {
    e.clipboardData?.setData("text/plain", text);
    e.preventDefault();
  };
  document.addEventListener("copy", put, true);
  const copied = document.execCommand("copy");
  document.removeEventListener("copy", put, true);
  if (!copied) console.error("cannot copy: the clipboard refused");
  // For the end-to-end test: whether the last copy was accepted (never the text).
  globalThis.__copyAccepted = copied;
};

// ------------------------------------------------------------------ settings

const AUTO_LOCK_CHOICES = [5, 15, 30, 60, 240];

function KeyringSetting(props: { keyring: UiKeyring }) {
  const k = () => props.keyring;
  const [removing, setRemoving] = createSignal<string | null>(null);
  const portable = () => k().methods.filter((m) => m.method === "password" || m.method === "recovery_code").length;
  const run = (command: Command) => send(command);
  return (
    <div class="setting column keyring-setting">
      <div class="setting-row">
        <span class="keyring-state" classList={{ open: k().unlocked }}>
          <LockIcon />
        </span>
        <span class="setting-text">
          <span class="setting-label">{k().name}</span>
          <span class="setting-note">
            {k().unlocked ? "Unlocked" : "Locked"}
            {k().unlocked && !k().protected ? " · its key could not be kept out of swap and core dumps" : ""}
          </span>
        </span>
        <Show
          when={k().unlocked}
          fallback={
            <button class="button" onClick={() => run({ cmd: "passwords", action: { do: "unlock", keyring: k().id } })}>
              Unlock
            </button>
          }
        >
          <button class="button" onClick={() => run({ cmd: "passwords", action: { do: "lock" } })}>
            Lock now
          </button>
        </Show>
      </div>
      <ul class="method-list">
        <For each={k().methods}>
          {(slot) => {
            const label = () => (slot.method ? METHOD_LABELS[slot.method].label : "Unknown method");
            const last = () => k().methods.length === 1 || ((slot.method === "password" || slot.method === "recovery_code") && portable() === 1);
            return (
              <li class="method-row">
                <span class="method-icon">{slot.method ? METHOD_LABELS[slot.method].icon() : <LockIcon />}</span>
                <span class="method-label">{label()}</span>
                <Show when={k().unlocked}>
                  <Show when={slot.method === "password"}>
                    <button class="button small" onClick={() => run({ cmd: "passwords", action: { do: "change_password", keyring: k().id, slot: slot.slot } })}>
                      Change
                    </button>
                  </Show>
                  <button
                    class="button small"
                    classList={{ danger: removing() === slot.slot }}
                    disabled={last()}
                    title={last() ? "Every keyring keeps a password or a recovery code" : "Remove this way to unlock"}
                    onClick={() => {
                      if (removing() !== slot.slot) return setRemoving(slot.slot);
                      setRemoving(null);
                      run({ cmd: "passwords", action: { do: "remove_method", keyring: k().id, slot: slot.slot } });
                    }}
                    onBlur={() => removing() === slot.slot && setRemoving(null)}
                  >
                    {removing() === slot.slot ? "Remove?" : "Remove"}
                  </button>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={k().unlocked}>
        <div class="keyring-actions">
          <For each={["password", "security_key", "tpm", "recovery_code"] as Method[]}>
            {(method) => (
              <button class="button small" onClick={() => run({ cmd: "passwords", action: { do: "add_method", keyring: k().id, method } })}>
                <PlusIcon /> {METHOD_LABELS[method].label}
              </button>
            )}
          </For>
          <button
            class="button small"
            title="New keys for everything in this keyring; ways to unlock are set up again and old copies of the keyring stop working with them"
            onClick={() => run({ cmd: "passwords", action: { do: "rotate", keyring: k().id } })}
          >
            Rotate keys
          </button>
        </div>
      </Show>
    </div>
  );
}

function LoginList() {
  const [query, setQuery] = createSignal("");
  const [deleting, setDeleting] = createSignal<string | null>(null);
  const [editing, setEditing] = createSignal<string | null>(null);
  onMount(() => send({ cmd: "passwords", action: { do: "show_logins", open: true } }));
  onCleanup(() => {
    send({ cmd: "passwords", action: { do: "show_logins", open: false } });
    setRevealed(null);
  });
  const shown = () => {
    const q = query().trim().toLowerCase();
    return (ui.passwords.logins ?? []).filter((l) => !q || l.site.includes(q) || l.username.toLowerCase().includes(q));
  };
  const run = (command: Command) => send(command);
  return (
    <div class="setting column login-list">
      <Show
        when={ui.passwords.logins}
        fallback={<span class="setting-note">Unlock the keyring to see the saved logins.</span>}
      >
        <input class="login-search" type="search" placeholder="Search sites and user names" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
        <Show when={shown().length > 0} fallback={<span class="setting-note">{query() ? "Nothing matches." : "No saved logins yet."}</span>}>
          <ul class="login-items">
            <For each={shown()}>
              {(login: UiLogin) => (
                <li class="login-item">
                  <div class="login-item-row">
                    <span class="login-item-text">
                      <span class="login-site">{login.site}</span>
                      <span class="login-user">
                        {login.username || "(no user name)"}
                        {login.container ? ` · ${login.container}` : ""}
                      </span>
                    </span>
                    <Show when={revealed()?.id === login.id}>
                      <code class="login-revealed">{revealed()?.password}</code>
                    </Show>
                    <button class="icon" title="Reveal (asks for an unlock method again)" aria-label="Reveal" onClick={() => run({ cmd: "passwords", action: { do: "reveal", id: login.id } })}>
                      <EyeIcon />
                    </button>
                    <button class="icon" title="Copy (asks for an unlock method again; cleared from the clipboard after 30 s)" aria-label="Copy" onClick={() => run({ cmd: "passwords", action: { do: "copy", id: login.id } })}>
                      <CopyIcon />
                    </button>
                    <button class="icon" title="Edit" aria-label="Edit" onClick={() => setEditing(editing() === login.id ? null : login.id)}>
                      <EditIcon />
                    </button>
                    <button
                      class="icon"
                      classList={{ danger: deleting() === login.id }}
                      title={deleting() === login.id ? "Click again to delete" : "Delete"}
                      aria-label="Delete"
                      onClick={() => {
                        if (deleting() !== login.id) return setDeleting(login.id);
                        setDeleting(null);
                        run({ cmd: "passwords", action: { do: "delete", id: login.id } });
                      }}
                      onBlur={() => deleting() === login.id && setDeleting(null)}
                    >
                      <TrashIcon />
                    </button>
                  </div>
                  <Show when={editing() === login.id}>
                    <LoginEditor login={login} done={() => setEditing(null)} />
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Show>
    </div>
  );
}

function LoginEditor(props: { login: UiLogin; done: () => void }) {
  let user!: HTMLInputElement;
  let password!: HTMLInputElement;
  let note!: HTMLTextAreaElement;
  const save = () => {
    const pw = password.value;
    const text = note.value;
    password.value = "";
    note.value = "";
    send({
      cmd: "passwords",
      action: { do: "edit", id: props.login.id, username: user.value, password: pw === "" ? null : pw, note: text === "" ? null : text },
    });
    props.done();
  };
  onCleanup(() => {
    if (password) password.value = "";
    if (note) note.value = "";
  });
  return (
    <form class="login-editor" onSubmit={(e) => (e.preventDefault(), save())}>
      <label>
        <span>User name</span>
        <input ref={user} value={props.login.username} spellcheck={false} />
      </label>
      <label>
        <span>New password</span>
        <input ref={password} type="password" placeholder="Unchanged" autocomplete="off" />
      </label>
      <label>
        <span>Note</span>
        <textarea ref={note} rows="2" placeholder={props.login.hasNote ? "Unchanged (it has one)" : "None"} />
      </label>
      <div class="card-actions">
        <button type="button" class="button small" onClick={() => props.done()}>
          Cancel
        </button>
        <button type="submit" class="button small primary">
          Save
        </button>
      </div>
    </form>
  );
}

registerCategory({
  id: "passwords",
  title: "Passwords & keys",
  description:
    "Saved logins are encrypted in a keyring that opens with a password, a recovery code, a security key or this computer's TPM. They are filled only when you pick one, only on the site they were saved on, never in private tabs.",
  icon: () => <KeyIcon />,
  order: 42,
  sections: () => {
    const p = ui.passwords;
    if (!p.available) {
      return [{ items: [{ kind: "custom", id: "unavailable", label: "Unavailable", render: () => <div class="setting"><span class="setting-error">{p.message ?? "The key vault is not running."}</span></div> }] }];
    }
    const message = p.message;
    const passwords = p.keyrings.filter((k) => k.passwords);
    const containers = p.keyrings.filter((k) => !k.passwords);
    return [
      {
        title: "Keyrings",
        items: [
          ...(message ? [{ kind: "custom" as const, id: "message", label: "Message", render: () => <div class="setting"><span class="setting-note keyring-message">{message}</span></div> }] : []),
          ...(p.created
            ? passwords.map((k) => ({ kind: "custom" as const, id: `keyring-${k.id}`, label: k.name, render: () => <KeyringSetting keyring={k} /> }))
            : [
                {
                  kind: "custom" as const,
                  id: "create",
                  label: "Set up saved passwords",
                  render: () => (
                    <button class="setting container-add" onClick={() => send({ cmd: "passwords", action: { do: "create" } })}>
                      <PlusIcon />
                      <span class="setting-label">Set up saved passwords</span>
                    </button>
                  ),
                },
              ]),
          ...containers.map((k) => ({ kind: "custom" as const, id: `keyring-${k.id}`, label: k.name, render: () => <KeyringSetting keyring={k} /> })),
          {
            kind: "custom" as const,
            id: "new-protected",
            label: "New protected container",
            render: () => (
              <button class="setting container-add" onClick={() => send({ cmd: "passwords", action: { do: "new_protected_container" } })}>
                <PlusIcon />
                <span class="setting-label">New protected container</span>
              </button>
            ),
          },
        ],
      },
      {
        title: "Locking",
        items: [
          {
            kind: "choice",
            id: "auto-lock",
            label: "Lock after",
            note: "Unlocked keyrings lock after this long without use",
            layout: "segmented",
            options: AUTO_LOCK_CHOICES.map((m) => ({ value: String(m), label: m >= 60 ? `${m / 60} h` : `${m} min` })),
            value: () => String(p.autoLockMinutes),
            set: (value) => send({ cmd: "passwords", action: { do: "set_auto_lock", minutes: Number(value) } }),
          },
        ],
      },
      {
        title: "Saved logins",
        items: [{ kind: "custom", id: "logins", label: "Saved logins", render: () => <LoginList /> }],
      },
    ];
  },
});
