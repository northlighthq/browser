// A WebAuthn request of the page (a security key, a passkey, a phone), drawn by the
// browser instead of Chrome's dialog (ADR 0073). It hangs from the address bar like
// the page's other questions, where no page can draw, and always names the site the
// request is for as Chrome checked it.
//
// The head stays while the steps change under it; each step enters with a short
// slide. Chrome's own text (localized, specific to the step) says what to do; the
// layout around it is ours. A PIN is read from its field when sent and the field is
// cleared at once; it is never kept in the page's state.

import { createMemo, For, Match, onMount, Show, Switch, type JSX } from "solid-js";
import { send } from "../app/bridge";
import type { UiWebAuthn } from "../bindings/UiWebAuthn";
import type { WebAuthnAnswer } from "../bindings/WebAuthnAnswer";
import type { WebAuthnMechanismKind } from "../bindings/WebAuthnMechanismKind";
import type { WebAuthnQr } from "../bindings/WebAuthnQr";
import type { WebAuthnStep } from "../bindings/WebAuthnStep";
import { BluetoothIcon, FingerprintIcon, KeyIcon, PhoneIcon, TokenIcon, UserIcon, WarningIcon } from "../components/icons";
import { NoticeActions, NoticeCard, NoticeHead, NoticeText } from "./card";

const MECHANISM_ICONS: Record<WebAuthnMechanismKind, () => JSX.Element> = {
  passkey: () => <KeyIcon size={16} />,
  security_key: () => <TokenIcon size={16} />,
  phone: () => <PhoneIcon size={16} />,
  other: () => <KeyIcon size={16} />,
};

function headIcon(step: WebAuthnStep): JSX.Element {
  switch (step.layout) {
    case "touch":
    case "touch_again":
    case "pin":
      return <TokenIcon size={16} />;
    case "phone":
    case "connecting":
      return <PhoneIcon size={16} />;
    case "bluetooth":
      return <BluetoothIcon size={16} />;
    case "fingerprint":
      return <FingerprintIcon size={16} />;
    case "error":
      return <WarningIcon size={16} />;
    default:
      return <KeyIcon size={16} />;
  }
}

/** The QR code as one path of dark modules, with the quiet zone phones need around it. */
function QrCode(props: { qr: WebAuthnQr }) {
  const path = createMemo(() => {
    const { size, modules } = props.qr;
    let d = "";
    for (let y = 0; y < size; y++) {
      let x = 0;
      while (x < size) {
        if (modules[y * size + x] !== "1") {
          x++;
          continue;
        }
        const start = x;
        while (x < size && modules[y * size + x] === "1") x++;
        d += `M${start} ${y}h${x - start}v1h${start - x}z`;
      }
    }
    return d;
  });
  const quiet = 4;
  return (
    <div class="webauthn-qr">
      <svg viewBox={`${-quiet} ${-quiet} ${props.qr.size + 2 * quiet} ${props.qr.size + 2 * quiet}`} shape-rendering="crispEdges" role="img" aria-label="QR code to scan with a phone">
        <path d={path()} fill="currentColor" />
      </svg>
    </div>
  );
}

/** Chrome's title and description for the step, under the head. */
function Lead(props: { step: WebAuthnStep }) {
  return (
    <>
      <Show when={props.step.title}>
        <p class="webauthn-lead">{props.step.title}</p>
      </Show>
      <Show when={props.step.description}>
        <NoticeText>{props.step.description}</NoticeText>
      </Show>
      <For each={props.step.additional}>{(line) => <NoticeText>{line}</NoticeText>}</For>
    </>
  );
}

/** The step's content, which enters anew with every step. */
function Body(props: { w: UiWebAuthn; answer: (answer: WebAuthnAnswer) => void; pin: (submit: () => void) => void }) {
  const step = () => props.w.step;
  let first: HTMLInputElement | undefined;
  let second: HTMLInputElement | undefined;
  const submitPin = () => {
    const rules = step().pin;
    if (!rules || !first) return;
    const pin = first.value;
    const confirmation = rules.new ? (second?.value ?? "") : null;
    first.value = "";
    if (second) second.value = "";
    props.answer({ do: "pin", pin, confirmation });
  };
  onMount(() => {
    props.pin(submitPin);
    queueMicrotask(() => first?.focus({ preventScroll: true }));
  });
  const waiting = (icon: JSX.Element, idle = false) => (
    <div class="vault-wait webauthn-wait">
      <span class="vault-pulse" classList={{ idle }} aria-hidden="true">
        {icon}
      </span>
      <Show when={step().title}>
        <p>{step().title}</p>
      </Show>
    </div>
  );
  return (
    <div class="webauthn-step">
      <Switch fallback={<Lead step={step()} />}>
        <Match when={step().layout === "mechanisms"}>
          <Lead step={step()} />
          <div class="webauthn-rows" role="list">
            <For each={step().mechanisms}>
              {(m, i) => (
                <button class="webauthn-row" role="listitem" disabled={step().disabled} onClick={() => props.answer({ do: "mechanism", index: i() })}>
                  <span class="webauthn-row-icon" aria-hidden="true">
                    {MECHANISM_ICONS[m.kind]()}
                  </span>
                  <span class="webauthn-row-text">
                    <span class="webauthn-row-name">{m.name}</span>
                    <Show when={m.detail}>
                      <span class="webauthn-row-detail">{m.detail}</span>
                    </Show>
                  </span>
                </button>
              )}
            </For>
          </div>
        </Match>
        <Match when={step().layout === "accounts"}>
          <Lead step={step()} />
          <div class="webauthn-rows" role="list">
            <For each={step().accounts}>
              {(a, i) => (
                <button class="webauthn-row" role="listitem" disabled={step().disabled} onClick={() => props.answer({ do: "account", index: i() })}>
                  <span class="webauthn-row-icon" aria-hidden="true">
                    <UserIcon />
                  </span>
                  <span class="webauthn-row-text">
                    <span class="webauthn-row-name">{a.display_name || a.name}</span>
                    <Show when={a.display_name && a.name !== a.display_name}>
                      <span class="webauthn-row-detail">{a.name}</span>
                    </Show>
                  </span>
                </button>
              )}
            </For>
          </div>
        </Match>
        <Match when={step().layout === "touch"}>
          {waiting(<TokenIcon size={26} />)}
          <Show when={step().description}>
            <NoticeText>{step().description}</NoticeText>
          </Show>
        </Match>
        <Match when={step().layout === "touch_again"}>{waiting(<TokenIcon size={26} />)}</Match>
        <Match when={step().layout === "connecting"}>
          <div class="vault-wait webauthn-wait">
            <span class="vault-spinner" aria-hidden="true" />
            <Show when={step().title}>
              <p>{step().title}</p>
            </Show>
          </div>
          <Show when={step().description}>
            <NoticeText>{step().description}</NoticeText>
          </Show>
        </Match>
        <Match when={step().pin}>
          {(rules) => (
            <form class="vault-form" classList={{ shake: !!step().error }} onSubmit={(e) => (e.preventDefault(), submitPin())}>
              <Lead step={{ ...step(), error: "" }} />
              <label class="vault-field">
                <span>{rules().new ? "New PIN" : "PIN"}</span>
                <input
                  ref={first}
                  type="password"
                  autocomplete="off"
                  spellcheck={false}
                  minLength={rules().min_length}
                  maxLength={63}
                  disabled={step().disabled}
                  aria-invalid={!!step().error}
                  classList={{ invalid: !!step().error }}
                  onKeyDown={(e) => {
                    if (e.key !== "Enter") return;
                    e.preventDefault();
                    if (rules().new) second?.focus();
                    else submitPin();
                  }}
                />
              </label>
              <Show when={rules().new}>
                <label class="vault-field">
                  <span>Type it again</span>
                  <input ref={second} type="password" autocomplete="off" spellcheck={false} maxLength={63} disabled={step().disabled} />
                </label>
              </Show>
              <Show when={rules().attempts !== null}>
                <p class="vault-hint" classList={{ warn: (rules().attempts ?? 9) <= 3 }}>
                  {rules().attempts === 1 ? "1 try left" : `${rules().attempts} tries left`} before the key locks
                </p>
              </Show>
            </form>
          )}
        </Match>
        <Match when={step().layout === "phone" && step().qr}>
          {(qr) => (
            <>
              <Lead step={step()} />
              <QrCode qr={qr()} />
              <Show when={step().security_key_too}>
                <p class="webauthn-or">
                  <TokenIcon size={14} />
                  <span>Or insert a security key</span>
                </p>
              </Show>
            </>
          )}
        </Match>
        <Match when={step().layout === "fingerprint"}>
          {waiting(<FingerprintIcon size={26} />)}
          <Show when={step().bio}>
            {(bio) => (
              <p class="vault-hint">
                {bio()[1] - bio()[0]} of {bio()[1]} touches
              </p>
            )}
          </Show>
          <Show when={step().description}>
            <NoticeText>{step().description}</NoticeText>
          </Show>
        </Match>
      </Switch>
      <Show when={step().error}>
        <NoticeText error>{step().error}</NoticeText>
      </Show>
    </div>
  );
}

export function WebAuthnNotice(props: { w: UiWebAuthn }) {
  const step = () => props.w.step;
  let submitPin: (() => void) | undefined;
  const answer = (answer: WebAuthnAnswer) =>
    send({ cmd: "answer_web_authn", request: props.w.request, generation: props.w.generation, answer });
  const accept = () => {
    if (step().pin) submitPin?.();
    else answer({ do: "accept" });
  };
  const title = () => (step().create ? "Create a passkey" : "Sign in with a passkey");
  return (
    <NoticeCard class="webauthn" tone={step().layout === "error" ? "danger" : "accent"} role="alertdialog" label={`${title()} for ${step().rp}`} focus onEscape={() => answer({ do: "cancel" })}>
      <Show when={step().activity || step().accept === "busy"}>
        <span class="webauthn-activity" aria-hidden="true" />
      </Show>
      <NoticeHead tone={step().layout === "error" ? "danger" : "accent"} icon={headIcon(step())} title={title()} sub={step().rp} />
      <Show when={step().user}>
        {(user) => (
          <p class="webauthn-account">
            <UserIcon />
            <span>{user().name || user().display_name}</span>
          </p>
        )}
      </Show>
      {/* A new step mounts a new body, which enters with its animation. */}
      <Show when={props.w.generation} keyed>
        {(_generation) => <Body w={props.w} answer={answer} pin={(submit) => (submitPin = submit)} />}
      </Show>
      <NoticeActions>
        <Show when={step().other}>
          {(label) => (
            <button class="button webauthn-other" disabled={step().disabled} onClick={() => answer({ do: "other_mechanism" })}>
              {label()}
            </button>
          )}
        </Show>
        <button class="button" onClick={() => answer({ do: "cancel" })}>
          {step().cancel ?? "Cancel"}
        </button>
        <Show when={step().accept !== "hidden"}>
          <button class="button primary" disabled={step().disabled || step().accept !== "enabled"} onClick={accept}>
            <Show when={step().accept === "busy"}>
              <span class="vault-spinner" aria-hidden="true" />
            </Show>
            {step().accept_label || "Continue"}
          </button>
        </Show>
      </NoticeActions>
    </NoticeCard>
  );
}
