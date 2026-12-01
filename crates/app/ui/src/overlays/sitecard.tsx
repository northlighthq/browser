// Site cards: the shield card (what blocking did on this page) and the lock card (the
// connection, the certificate and the data the site keeps), opened from the address
// bar's icons. Like the menus they are drawn on the surface over the window
// (surface.tsx): the browser gathers what a card shows (`UiSiteCard`), this page draws
// it out of sight and reports its size, the browser places it below its icon and
// sizes the surface once, and the card springs open from the icon.
//
// What a card shows is browsing data. It is kept only while the card is open and
// dropped when it closes; it never holds a cookie value or a full URL.

import { createEffect, createSignal, For, type JSX, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import { formatBytes } from "../app/address";
import type { CardKind } from "../bindings/CardKind";
import type { CardSession } from "../bindings/CardSession";
import type { LockCard } from "../bindings/LockCard";
import type { Node } from "../bindings/Node";
import type { Pending } from "../bindings/Pending";
import type { ShieldCard } from "../bindings/ShieldCard";
import type { UiCardRef } from "../bindings/UiCardRef";
import type { UiSiteCard } from "../bindings/UiSiteCard";
import { send } from "../app/bridge";
import { BoxIcon, ChevronRightIcon, CloseIcon, CopyIcon, IncognitoIcon, InsecureIcon, LockIcon, ShieldIcon, TrashIcon } from "../components/icons";
import { ui } from "../app/store";
import { current, endSurface, visible } from "../layout/surface";

declare global {
  // The open card's contents, read by the end-to-end tests through DevTools (which
  // check that no cookie value ever reaches this page).
  var siteCard: UiSiteCard | undefined;
}

/** How long a card's closing animation runs, in ms; matches styles.css. */
const CARD_CLOSE_MS = 120;
/** Subject alternative names shown before "Show all". */
const NAMES_SHOWN = 4;

const [data, setData] = createSignal<UiSiteCard | null>(null);
/** The card on the surface, while it is drawn (closing included). */
const [shown, setShown] = createSignal<UiCardRef | null>(null);
const [closing, setClosing] = createSignal(false);
/** Cards this page closed itself, ignored while the browser still lists them. */
let closedHere = -1;
/** The press on an icon found that icon's card on screen (or closing): its click closes
 * the card instead of opening it again. Decided at the press, before the focus leaving
 * the card can close it, so it does not depend on which comes first. */
let pressedOpen: CardKind | null = null;

/** Takes in what a card shows; the browser sends it again whenever it changes. */
export function onSiteCard(message: UiSiteCard) {
  if (ui.card?.token !== message.token) return;
  globalThis.siteCard = message;
  setData(message);
}

/** A card is open: the address bar marks its icon. */
export const openCard = () => (shown() && !closing() ? shown()?.card : null);

const rect = (el: Element): [number, number, number, number] => {
  const r = el.getBoundingClientRect();
  return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
};

/** A press on `kind`'s icon: notes whether its card is on screen (see `pressedOpen`). */
export function pressSiteIcon(kind: CardKind) {
  pressedOpen = untrack(shown)?.card === kind ? kind : null;
}

/**
 * Opens `kind`'s card from `icon` (an element of this page or the top bar's), below
 * the address field it sits in; a click on the icon of the card on screen closes it.
 */
export function openSiteCard(kind: CardKind, icon: HTMLElement, topBar: boolean) {
  const toggle = pressedOpen === kind;
  pressedOpen = null;
  if (toggle) {
    dismiss(false);
    return;
  }
  send({
    cmd: "open_site_card",
    card: kind,
    anchor: rect(icon),
    field: rect(icon.closest(".omnibox") ?? icon),
    top_bar: topBar,
  });
}

function finish() {
  const card = untrack(shown);
  if (!card) return;
  closedHere = card.token;
  setClosing(true);
  setTimeout(() => {
    if (untrack(shown)?.token === card.token && untrack(closing)) {
      setShown(null);
      setData(null);
      globalThis.siteCard = undefined;
      endSurface(card.token, true);
    }
  }, CARD_CLOSE_MS);
}

/** Closes the card; `refocus` gives the keyboard focus back to where it was opened. */
function dismiss(refocus: boolean) {
  const card = untrack(shown);
  if (!card || untrack(closing)) return;
  finish();
  send({ cmd: "close_site_card", card: card.token, refocus });
}

// ------------------------------------------------------------------ shared pieces

const ready = <T,>(p: Pending<T>): T | null => (p.state === "ready" ? p.value : null);
const failed = <T,>(p: Pending<T>): string | null => (p.state === "failed" ? p.value : null);
const reducedMotion = () => globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

/**
 * A number that counts up from zero when the card appears. Its final text is laid out
 * (invisibly) in the same cell, so its width never changes while it counts and the card
 * keeps the size it was placed with.
 */
function CountUp(props: { value: number; format?: ((n: number) => string) | undefined }) {
  const format = (n: number) => (props.format ?? ((x: number) => x.toLocaleString("en")))(n);
  const [shownValue, setShownValue] = createSignal(0);
  let frame = 0;
  createEffect(() => {
    const target = props.value;
    if (reducedMotion()) {
      setShownValue(target);
      return;
    }
    // Counts once the card is on screen, from zero the first time.
    if (!visible()) return;
    const from = untrack(shownValue);
    const start = performance.now();
    const step = (now: number) => {
      const t = Math.min(1, (now - start) / COUNT_MS);
      // Ease out: fast at first, settling like the spring.
      const eased = 1 - (1 - t) ** 3;
      setShownValue(Math.round(from + (target - from) * eased));
      if (t < 1) frame = requestAnimationFrame(step);
    };
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(step);
  });
  onCleanup(() => cancelAnimationFrame(frame));
  return (
    <span class="count">
      <span class="count-final" aria-hidden="true">
        {format(props.value)}
      </span>
      <span class="count-now">{format(shownValue())}</span>
    </span>
  );
}

/** How long a number counts up, in ms. */
const COUNT_MS = 520;

/** A summary figure under the card's verdict. */
function Stat(props: { value: number; label: string; format?: ((n: number) => string) | undefined; tone?: "warn" | "bad" | undefined }) {
  return (
    <div class="card-stat" classList={{ warn: props.tone === "warn", bad: props.tone === "bad" }}>
      <span class="card-stat-value">
        <CountUp value={props.value} format={props.format} />
      </span>
      <span class="card-stat-label">{props.label}</span>
    </div>
  );
}

/** A text figure (no count-up) in the same row of figures. */
function StatText(props: { value: string; label: string; tone?: "warn" | "bad" | undefined }) {
  return (
    <div class="card-stat" classList={{ warn: props.tone === "warn", bad: props.tone === "bad" }}>
      <span class="card-stat-value">{props.value}</span>
      <span class="card-stat-label">{props.label}</span>
    </div>
  );
}

/** Folded sections, remembered while the browser runs (not per site). */
const folds = new Map<string, boolean>();

/** A section that folds: its header shows a summary, its body slides in when opened. */
function Fold(props: { id: string; title: string; folded: boolean; summary?: JSX.Element; plugin?: string | null; children: JSX.Element }) {
  const [open, setOpen] = createSignal(!(folds.get(props.id) ?? props.folded));
  const toggle = () => {
    const next = !open();
    folds.set(props.id, !next);
    setOpen(next);
  };
  return (
    <section class="card-section" classList={{ open: open() }} data-section={props.id}>
      <button class="card-fold" aria-expanded={open()} onClick={toggle}>
        <span class="card-fold-title">
          {props.title}
          <Show when={props.plugin}>{(name) => <span class="card-plugin">{name()}</span>}</Show>
        </span>
        <span class="card-fold-summary">{props.summary}</span>
        <span class="card-chevron">
          <ChevronRightIcon />
        </span>
      </button>
      <Show when={open()}>
        <div class="card-fold-body">{props.children}</div>
      </Show>
    </section>
  );
}

/** The verdict at the top of a card: a large state icon in the card's accent, one line. */
function Hero(props: { icon: JSX.Element; title: string; site: string; session: CardSession; note?: string }) {
  return (
    <header class="card-hero">
      <span class="card-hero-icon">{props.icon}</span>
      <div class="card-hero-text">
        <h2>{props.title}</h2>
        <p class="card-site">
          <span class="card-site-host">{props.site}</span>
          <Switch>
            <Match when={props.session.kind === "private"}>
              <span class="card-session">
                <IncognitoIcon size={11} />
                Private
              </span>
            </Match>
            <Match when={props.session.kind === "container" && props.session}>
              {(c) => (
                <span class="card-session">
                  <BoxIcon />
                  {c().name}
                </span>
              )}
            </Match>
          </Switch>
        </p>
      </div>
    </header>
  );
}

const sessionNote = (session: CardSession) =>
  session.kind === "private"
    ? "This private tab's cookies and storage are its own and end with its session."
    : session.kind === "container"
      ? `The container “${session.name}” keeps its own cookies and storage.`
      : null;

// ------------------------------------------------------------------ the component model

/**
 * Draws a component tree of a section (docs/plugins.md, section 10.2), validated by the
 * browser. Text is set as text, tones map to the theme's tokens, and switches and
 * buttons send only their key.
 */
function Component(props: { node: Node; section: string; token: number; index?: number }): JSX.Element {
  const act = (key: string, on: boolean | null) => send({ cmd: "site_card_action", card: props.token, section: props.section, key, on });
  const n = props.node;
  switch (n.kind) {
    case "stack":
      return (
        <div class={`cm-stack ${n.direction} gap-${n.gap}`}>
          <For each={n.children}>{(child) => <Component node={child} section={props.section} token={props.token} />}</For>
        </div>
      );
    case "divider":
      return <hr class="cm-divider" />;
    case "text":
      return <p class={`cm-text tone-${n.tone} size-${n.size}`}>{n.text}</p>;
    case "badge":
      return <span class={`cm-badge tone-${n.tone}`}>{n.text}</span>;
    case "meter":
      return (
        <div class={`cm-meter tone-${n.tone}`}>
          <div class="cm-meter-head">
            <span class="cm-meter-label" title={n.label}>
              {n.label}
            </span>
            <span class="cm-meter-value">
              <CountUp value={n.value} />
            </span>
          </div>
          <div class="cm-meter-track">
            {/* CSSOM properties are allowed by the page's Content-Security-Policy. */}
            <span
              class="cm-meter-fill"
              ref={(el) => {
                el.style.setProperty("--fill", String(n.max > 0 ? n.value / n.max : 0));
                el.style.setProperty("--i", String(props.index ?? 0));
              }}
            />
          </div>
          <Show when={n.tags.length > 0}>
            <div class="cm-meter-tags">
              <For each={n.tags}>{(tag) => <span class="cm-tag">{tag}</span>}</For>
            </div>
          </Show>
        </div>
      );
    case "list":
      return (
        <ul class="cm-list">
          <For each={n.items}>
            {(item, i) => (
              <li class="cm-item" data-key={item.key}>
                <For each={item.children}>
                  {(child) => <Component node={child} section={props.section} token={props.token} index={i()} />}
                </For>
              </li>
            )}
          </For>
        </ul>
      );
    case "toggle":
      return (
        <label class="cm-toggle" classList={{ disabled: !n.enabled }} data-key={n.key}>
          <span class="cm-toggle-text">
            <span class="cm-toggle-label">{n.label}</span>
            <Show when={n.note}>
              <span class="cm-toggle-note">{n.note}</span>
            </Show>
          </span>
          <input type="checkbox" class="switch-input" checked={n.on} disabled={!n.enabled} onChange={(e) => act(n.key, e.currentTarget.checked)} />
        </label>
      );
    case "button":
      return (
        <button class={`button cm-button tone-${n.tone}`} data-key={n.key} onClick={() => act(n.key, null)}>
          {n.label}
        </button>
      );
  }
}

// ------------------------------------------------------------------ shield card

function ShieldBody(props: { card: UiSiteCard; shield: ShieldCard }) {
  const s = () => props.shield;
  const protecting = () => s().enabled && !s().allowed;
  const title = () =>
    !s().enabled ? "Blocking is off" : s().allowed ? "Ads allowed on this site" : s().requests === 0 ? "Nothing to block" : "Trackers blocked";
  return (
    <>
      <Hero icon={<ShieldIcon />} title={title()} site={props.card.site} session={props.card.session} />
      <div class="card-stats">
        <Stat value={s().requests} label={s().requests === 1 ? "request" : "requests"} />
        <Stat value={s().hosts} label={s().hosts === 1 ? "host" : "hosts"} />
        <Stat value={s().thirdPartyHosts} label="third-party" tone={s().thirdPartyHosts > 0 && protecting() ? "warn" : undefined} />
        <Stat value={s().cosmeticRules} label="hiding rules" />
      </div>
      <For each={s().sections}>
        {(section) => (
          <Fold
            id={section.id}
            title={section.title}
            folded={section.folded}
            plugin={section.plugin}
            summary={
              section.id === "browser.hosts" && s().hosts > 0 ? (
                <CountUp value={s().hosts} />
              ) : section.id === "browser.site" ? (
                protecting() ? (s().hidingOff ? "Blocking, not hiding" : "On") : "Off"
              ) : undefined
            }
          >
            <Component node={section.node} section={section.id} token={props.card.token} />
          </Fold>
        )}
      </For>
      <Show when={sessionNote(props.card.session)}>{(note) => <p class="card-note">{note()}</p>}</Show>
    </>
  );
}

// ------------------------------------------------------------------ lock card

const SECURITY_TITLES = {
  secure: "Connection is secure",
  mixed: "Partly secure",
  not_secure: "Not secure",
  local: "Local page",
} as const;

function LockBody(props: { card: UiSiteCard; lock: LockCard }) {
  const l = () => props.lock;
  const security = () => l().connection.security;
  const [allNames, setAllNames] = createSignal(false);
  const [confirming, setConfirming] = createSignal(false);
  const cert = () => l().certificate;
  const cookies = () => ready(l().cookies);
  const storage = () => ready(l().storage);
  const daysLeft = () => {
    const v = cert()?.validity ?? "";
    const m = /(\d+) more day/.exec(v);
    return m ? Number(m[1]) : null;
  };
  return (
    <>
      <Hero
        icon={
          <Show when={security() === "secure"} fallback={<InsecureIcon />}>
            <LockIcon />
          </Show>
        }
        title={SECURITY_TITLES[security()]}
        site={props.card.site}
        session={props.card.session}
      />
      <p class="card-summary">{l().connection.summary}</p>
      <div class="card-stats">
        <StatText
          value={l().connection.protocol ?? l().connection.scheme.toUpperCase()}
          label={l().connection.protocol ? "encrypted" : "unencrypted"}
          tone={l().connection.protocol ? undefined : "bad"}
        />
        <Show when={cert()}>
          {(c) => (
            <Show when={daysLeft() !== null} fallback={<StatText value={c().expiredOrNotYet ? "!" : "—"} label={c().validity.toLowerCase()} tone="bad" />}>
              <Stat value={daysLeft() ?? 0} label="days left" tone={(daysLeft() ?? 0) < 14 ? "warn" : undefined} />
            </Show>
          )}
        </Show>
        <Show when={cookies()}>{(c) => <Stat value={c().total} label={c().total === 1 ? "cookie" : "cookies"} />}</Show>
        <Show when={storage()}>{(u) => <Stat value={u().bytes} label="stored" format={(n) => (n > 0 ? formatBytes(n) : "0 B")} />}</Show>
      </div>
      <Show when={l().connection.problems.length > 0 || l().connection.mixedContent || l().connection.obsoleteProtocol}>
        <div class="card-problems">
          <For each={l().connection.problems}>
            {(p) => (
              <p class="card-problem" classList={{ minor: p.minor }}>
                {p.text}
              </p>
            )}
          </For>
          <Show when={l().connection.mixedContent}>{(m) => <p class="card-problem minor">{m()}</p>}</Show>
          <Show when={l().connection.obsoleteProtocol}>
            <p class="card-problem">The protocol is obsolete and no longer considered secure.</p>
          </Show>
        </div>
      </Show>
      <Show when={cert()}>
        {(c) => (
          <Fold id="lock.certificate" title="Certificate" folded={true} summary={c().issuer}>
            <dl class="card-facts">
              <dt>Issued to</dt>
              <dd>{c().subject}</dd>
              <dt>Issued by</dt>
              <dd>{c().issuer}</dd>
              <dt>Validity</dt>
              <dd>
                <span classList={{ "card-bad": c().expiredOrNotYet }}>{c().validity}</span>
                <span class="card-quiet">From {c().validFrom ?? "an unreadable date"}</span>
                <span class="card-quiet">Until {c().validUntil ?? "an unreadable date"}</span>
              </dd>
              <dt>Names</dt>
              <dd>
                <Show when={c().namesError === null} fallback={<span class="card-quiet">Could not be read: {c().namesError}</span>}>
                  <Show when={c().namesTotal > 0} fallback={<span class="card-quiet">None listed</span>}>
                    <For each={allNames() ? c().names : c().names.slice(0, NAMES_SHOWN)}>{(n) => <span class="card-mono">{n}</span>}</For>
                    <Show when={!allNames() && c().names.length > NAMES_SHOWN}>
                      <button class="card-link" onClick={() => setAllNames(true)}>
                        Show all {c().namesTotal}
                      </button>
                    </Show>
                    <Show when={allNames() && c().namesTotal > c().names.length}>
                      <span class="card-quiet">and {c().namesTotal - c().names.length} more</span>
                    </Show>
                  </Show>
                </Show>
              </dd>
              <dt>SHA-256</dt>
              <dd class="card-mono card-hash">
                <For each={c().sha256.split(":")}>
                  {(pair, i) => (
                    <>
                      {i() > 0 ? ":" : ""}
                      <wbr />
                      {pair}
                    </>
                  )}
                </For>
              </dd>
            </dl>
            {/* The chain the server sent, the site's certificate first. */}
            <ol class="card-chain">
              <For each={c().chainCerts}>
                {(entry, i) => (
                  <li class="card-chain-item">
                    <span class="card-chain-dot" aria-hidden="true" />
                    <span class="card-chain-text">
                      <span class="card-chain-name">{entry.subject}</span>
                      <span class="card-quiet">{i() === 0 ? "This site" : `Issued by ${entry.issuer}`}</span>
                    </span>
                    <button class="card-icon-button" title="Copy as PEM" aria-label={`Copy ${entry.subject} as PEM`} onClick={() => send({ cmd: "copy_certificate", card: props.card.token, index: i() })}>
                      <CopyIcon />
                    </button>
                  </li>
                )}
              </For>
            </ol>
          </Fold>
        )}
      </Show>
      <Show when={l().cookies.state !== "none"}>
        <Fold id="lock.cookies" title="Cookies" folded={false} summary={cookies() ? <CountUp value={cookies()?.total ?? 0} /> : undefined}>
          <Switch>
            <Match when={l().cookies.state === "loading"}>
              <p class="card-quiet">Reading…</p>
            </Match>
            <Match when={failed(l().cookies)}>{(why) => <p class="card-problem">{why()}</p>}</Match>
            <Match when={cookies()}>
              {(list) => (
                <Show when={list().cookies.length > 0} fallback={<p class="card-quiet">This site has no cookies in this session.</p>}>
                  <ul class="card-cookies">
                    <For each={list().cookies}>
                      {(cookie, i) => (
                        <li class="cookie">
                          <span class="cookie-text">
                            <span class="card-mono cookie-name">{cookie.name}</span>
                            <span class="cookie-meta">
                              <span>{cookie.domain + cookie.path}</span>
                              <span>{cookie.expires === null ? "session" : `until ${cookie.expires.slice(0, 10)}`}</span>
                            </span>
                            <span class="cookie-flags">
                              <Show when={cookie.secure}>
                                <span class="cm-tag">Secure</span>
                              </Show>
                              <Show when={cookie.httpOnly}>
                                <span class="cm-tag">HttpOnly</span>
                              </Show>
                              <Show when={cookie.sameSite !== "Unspecified"}>
                                <span class="cm-tag">SameSite={cookie.sameSite}</span>
                              </Show>
                            </span>
                          </span>
                          <button
                            class="card-icon-button"
                            title="Delete this cookie"
                            aria-label={`Delete the cookie ${cookie.name}`}
                            onClick={() => send({ cmd: "delete_cookie", card: props.card.token, index: i() })}
                          >
                            <CloseIcon size={11} />
                          </button>
                        </li>
                      )}
                    </For>
                  </ul>
                  <Show when={list().total > list().cookies.length}>
                    <p class="card-quiet card-more">and {list().total - list().cookies.length} more</p>
                  </Show>
                </Show>
              )}
            </Match>
          </Switch>
        </Fold>
      </Show>
      <Show when={l().storage.state !== "none"}>
        <Fold id="lock.storage" title="Storage" folded={false} summary={storage() ? (storage()?.bytes ? formatBytes(storage()?.bytes ?? 0) : "Empty") : undefined}>
          <Switch>
            <Match when={l().storage.state === "loading"}>
              <p class="card-quiet">Reading…</p>
            </Match>
            <Match when={failed(l().storage)}>{(why) => <p class="card-problem">{why()}</p>}</Match>
            <Match when={storage()}>
              {(use) => (
                <Show when={use().parts.length > 0} fallback={<p class="card-quiet">Nothing stored by this site.</p>}>
                  <ul class="cm-list">
                    <For each={use().parts}>
                      {(part, i) => (
                        <li class="cm-item storage-part" data-storage={part.storageType}>
                          <div class="cm-meter tone-accent">
                            <div class="cm-meter-head">
                              <span class="cm-meter-label">{part.what}</span>
                              <span class="cm-meter-value">{formatBytes(part.bytes)}</span>
                            </div>
                            <div class="cm-meter-track">
                              <span
                                class="cm-meter-fill"
                                ref={(el) => {
                                  el.style.setProperty("--fill", String(use().bytes > 0 ? part.bytes / use().bytes : 0));
                                  el.style.setProperty("--i", String(i()));
                                }}
                              />
                            </div>
                          </div>
                          <button
                            class="card-icon-button"
                            title={`Clear ${part.what}`}
                            aria-label={`Clear the site's ${part.what}`}
                            onClick={() => send({ cmd: "clear_site_storage", card: props.card.token, storage: part.storageType })}
                          >
                            <TrashIcon />
                          </button>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              )}
            </Match>
          </Switch>
        </Fold>
      </Show>
      <Show when={l().cookies.state !== "none"}>
        <Fold id="lock.permissions" title="Permissions" folded={true} summary={l().permissions.length > 0 ? String(l().permissions.length) : "None asked"}>
          <Show when={l().permissions.length > 0} fallback={<p class="card-quiet">No requests from this site while the browser runs.</p>}>
            <dl class="card-facts permissions">
              <For each={l().permissions}>
                {(p) => (
                  <>
                    <dt>{p.what.charAt(0).toUpperCase() + p.what.slice(1)}</dt>
                    <dd classList={{ "card-good": p.allowed }}>{p.allowed ? "Allowed" : p.automatic ? "Denied without asking" : "Blocked"}</dd>
                  </>
                )}
              </For>
            </dl>
          </Show>
        </Fold>
      </Show>
      <Show when={sessionNote(props.card.session)}>{(note) => <p class="card-note">{note()}</p>}</Show>
      <Show when={l().canClear}>
        <footer class="card-foot">
          <Show
            when={confirming()}
            fallback={
              <>
                <Show when={l().cleared}>
                  <span class="card-done">Site data cleared</span>
                </Show>
                <Show when={l().clearError}>{(e) => <span class="card-problem card-done">{e()}</span>}</Show>
                <button class="button" onClick={() => setConfirming(true)}>
                  Clear site data…
                </button>
              </>
            }
          >
            <p class="card-confirm">Delete the cookies and stored data of {props.card.site} in this session? You may be signed out.</p>
            <div class="card-actions">
              <button class="button" onClick={() => setConfirming(false)}>
                Cancel
              </button>
              <button
                class="button danger"
                onClick={() => {
                  setConfirming(false);
                  send({ cmd: "clear_site_data", card: props.card.token });
                }}
              >
                Clear
              </button>
            </div>
          </Show>
        </footer>
      </Show>
    </>
  );
}

/** The card's accent: green when all is well, amber for partial, red for danger. */
function accentOf(card: UiSiteCard): "good" | "warn" | "bad" | "neutral" {
  if (card.lock) {
    const security = card.lock.connection.security;
    return security === "secure" ? "good" : security === "mixed" ? "warn" : security === "not_secure" ? "bad" : "neutral";
  }
  if (card.shield) return card.shield.enabled && !card.shield.allowed ? "good" : "neutral";
  return "neutral";
}

/**
 * The open card, drawn on the surface over the window; mounted once in the surface's
 * document.
 */
export function CardLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window & typeof globalThis;
  let el: HTMLDivElement | undefined;
  let observer: ResizeObserver | undefined;

  createEffect(() => {
    const card = ui.card;
    const now = untrack(shown);
    if (card && card.token !== closedHere) {
      if (now?.token !== card.token) {
        if (now) endSurface(now.token, false);
        setClosing(false);
        if (untrack(data)?.token !== card.token) setData(null);
        setShown({ token: card.token, card: card.card });
      }
    } else if (now && !untrack(closing)) {
      // Closed by the browser: a tab switch, a navigation, a menu.
      finish();
    }
  });

  /** The size last reported, per card: the browser places a card again only when it changes. */
  let reported = "";
  const layout = () => {
    const card = untrack(shown);
    if (!el || !card || untrack(closing)) return;
    const size: [number, number] = [el.offsetWidth, el.offsetHeight];
    const key = `${card.token}:${size.join("x")}`;
    if (key === reported) return;
    reported = key;
    send({ cmd: "layout_site_card", card: card.token, size });
  };

  // Placed by the browser; CSSOM properties are allowed by the page's
  // Content-Security-Policy. The card springs open from its icon.
  createEffect(() => {
    const use = current();
    const card = shown();
    const d = data();
    if (!el || !use || !card || use.token !== card.token || !d) return;
    const at = use.panels[0];
    if (!at) return;
    el.style.setProperty("--menu-x", `${at.x}px`);
    el.style.setProperty("--menu-y", `${at.y}px`);
    const [ax, ay, aw, ah] = d.anchor;
    const originX = ax + aw / 2 - (use.x + at.x);
    const originY = ay + ah / 2 - (use.y + at.y);
    el.style.setProperty("--origin", `${Math.round(originX)}px ${Math.round(originY)}px`);
  });

  createEffect(() => {
    if (visible() && shown() && current()?.token === shown()?.token) el?.focus({ preventScroll: true });
  });

  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && untrack(shown) && !untrack(closing)) {
      e.preventDefault();
      e.stopPropagation();
      dismiss(true);
    }
  };
  const onPointerDown = (e: PointerEvent) => {
    // A press on the surface around the card (its shadow) is never on the card's icon.
    if (untrack(shown) && !(e.target as Element | null)?.closest?.(".site-card")) dismiss(false);
  };
  // The focus left for another view: usually a press there, maybe on the card's icon.
  const onBlur = () => dismiss(false);
  doc.addEventListener("keydown", onKey, true);
  doc.addEventListener("pointerdown", onPointerDown, true);
  win.addEventListener("blur", onBlur);
  onCleanup(() => {
    doc.removeEventListener("keydown", onKey, true);
    doc.removeEventListener("pointerdown", onPointerDown, true);
    win.removeEventListener("blur", onBlur);
  });

  const Card = (cardProps: { card: UiSiteCard }) => {
    onMount(() => {
      // Measured at once and whenever the browser sends new contents: put away outside
      // the window the surface may draw no frames (X11), and resize observations come
      // only with frames. While it is on the window the observer follows changes made
      // in the card itself (all names shown, the confirmation). Created from the
      // surface's own window: Chromium delivers observations in the observing realm's
      // frames (see the suggestions in main.tsx).
      queueMicrotask(layout);
      observer = new win.ResizeObserver(layout);
      if (el) observer.observe(el);
    });
    createEffect(on(data, () => queueMicrotask(layout), { defer: true }));
    onCleanup(() => observer?.disconnect());
    return (
      <div
        ref={el}
        class="site-card"
        classList={{
          placed: current()?.token === cardProps.card.token,
          closing: closing(),
          [`accent-${accentOf(cardProps.card)}`]: true,
        }}
        role="dialog"
        tabindex="-1"
        aria-label={cardProps.card.card === "shield" ? `Blocking on ${cardProps.card.site}` : `Connection and site data of ${cardProps.card.site}`}
      >
        <div class="site-card-scroll" ref={(s) => s.style.setProperty("max-height", `${cardProps.card.maxHeight}px`)}>
          <Switch>
            <Match when={cardProps.card.shield}>{(s) => <ShieldBody card={cardProps.card} shield={s()} />}</Match>
            <Match when={cardProps.card.lock}>{(l) => <LockBody card={cardProps.card} lock={l()} />}</Match>
          </Switch>
        </div>
      </div>
    );
  };

  return (
    <div class="card-layer">
      {/* One card per token: new contents update it in place, keeping what the user
          opened in it (all names, the confirmation). */}
      <Show when={shown()?.token} keyed>
        {(token) => <Show when={data()?.token === token && data()}>{(d) => <Card card={d()} />}</Show>}
      </Show>
    </div>
  );
}
