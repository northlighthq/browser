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
import { formatBytes } from "./address";
import type { CardKind } from "./bindings/CardKind";
import type { CardSession } from "./bindings/CardSession";
import type { LockCard } from "./bindings/LockCard";
import type { Pending } from "./bindings/Pending";
import type { ShieldCard } from "./bindings/ShieldCard";
import type { UiCardRef } from "./bindings/UiCardRef";
import type { UiSiteCard } from "./bindings/UiSiteCard";
import { send } from "./bridge";
import { BoxIcon, IncognitoIcon, InsecureIcon, ShieldIcon, SiteIcon } from "./icons";
import { ui } from "./store";
import { current, endSurface, visible } from "./surface";

declare global {
  // The open card's contents, read by the end-to-end tests through DevTools (which
  // check that no cookie value ever reaches this page).
  var siteCard: UiSiteCard | undefined;
}

/** How long a card's closing animation runs, in ms; matches styles.css. */
const CARD_CLOSE_MS = 120;
/** A press outside a card closes it; if the press was on the icon that opened it, its
 * click must not open it again. Clicks this soon after such a close are ignored, in ms. */
const REOPEN_GUARD_MS = 400;
/** Subject alternative names shown before "Show all". */
const NAMES_SHOWN = 4;

const [data, setData] = createSignal<UiSiteCard | null>(null);
/** The card on the surface, while it is drawn (closing included). */
const [shown, setShown] = createSignal<UiCardRef | null>(null);
const [closing, setClosing] = createSignal(false);
/** Cards this page closed itself, ignored while the browser still lists them. */
let closedHere = -1;
let lastClose: { kind: CardKind; at: number } | null = null;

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

/**
 * Opens `kind`'s card from `icon` (an element of this page or the top bar's), below
 * the address field it sits in, unless the same press just closed it.
 */
export function openSiteCard(kind: CardKind, icon: HTMLElement, topBar: boolean) {
  if (lastClose?.kind === kind && performance.now() - lastClose.at < REOPEN_GUARD_MS) return;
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

/**
 * Closes the card; `refocus` gives the keyboard focus back to where it was opened.
 * `pressed` marks a close by a press elsewhere in the window, which may be on the card's
 * icon: that press's click must not open the card again.
 */
function dismiss(refocus: boolean, pressed: boolean) {
  const card = untrack(shown);
  if (!card || untrack(closing)) return;
  if (pressed) lastClose = { kind: card.card, at: performance.now() };
  finish();
  send({ cmd: "close_site_card", card: card.token, refocus });
}

const sessionNote = (session: CardSession): JSX.Element => (
  <Switch>
    <Match when={session.kind === "private"}>
      <p class="card-note">
        <IncognitoIcon size={13} />
        <span>Private tab: its cookies and storage are its own and end when its last tab closes.</span>
      </p>
    </Match>
    <Match when={session.kind === "container" && session}>
      {(c) => (
        <p class="card-note">
          <BoxIcon />
          <span>In the container “{c().name}”: its cookies and storage are separate from other tabs.</span>
        </p>
      )}
    </Match>
  </Switch>
);

/** What a part that arrives later holds, once it is there. */
const ready = <T,>(p: Pending<T>): T | null => (p.state === "ready" ? p.value : null);
/** Why a part that arrives later could not be read. */
const failed = <T,>(p: Pending<T>): string | null => (p.state === "failed" ? p.value : null);

const plural = (n: number, one: string, many: string) => `${n.toLocaleString("en")} ${n === 1 ? one : many}`;

function ShieldBody(props: { card: UiSiteCard; shield: ShieldCard }) {
  const s = () => props.shield;
  return (
    <>
      <header class="card-head">
        <span class="card-badge" classList={{ off: !s().enabled || s().allowed }}>
          <ShieldIcon />
        </span>
        <div class="card-title">
          <h2>{s().requests === 0 ? "Nothing blocked" : plural(s().requests, "request blocked", "requests blocked")}</h2>
          <p class="card-site">{props.card.site}</p>
        </div>
      </header>
      <label class="card-toggle">
        <span class="card-toggle-text">
          <span>Block ads and trackers on this site</span>
          <span class="card-quiet">
            {!s().enabled
              ? "Blocking is turned off in the settings."
              : s().allowed
                ? "Allowed on this site in every tab until the browser closes."
                : "Turn off to allow them until the browser closes. The page reloads."}
          </span>
        </span>
        <input
          type="checkbox"
          class="switch-input"
          checked={!s().allowed}
          disabled={!s().enabled}
          onChange={(e) => send({ cmd: "set_site_allowed", allowed: !e.currentTarget.checked })}
        />
      </label>
      <Show when={s().hosts.length > 0}>
        <section class="card-section">
          <h3>Blocked hosts</h3>
          <ul class="card-list hosts">
            <For each={s().hosts}>
              {(h) => (
                <li class="card-row host">
                  <span class="card-key" title={h.host}>
                    {h.host}
                  </span>
                  <Show when={h.thirdParty}>
                    <span class="card-tag">third-party</span>
                  </Show>
                  <span class="card-count">{h.requests.toLocaleString("en")}</span>
                </li>
              )}
            </For>
          </ul>
          <Show when={s().otherRequests > 0}>
            <p class="card-quiet card-more">and {plural(s().otherRequests, "request", "requests")} to other hosts</p>
          </Show>
        </section>
      </Show>
      <section class="card-section">
        <div class="card-row">
          <span class="card-label">Hiding rules</span>
          <span class="card-value">{s().cosmeticRules.toLocaleString("en")} applied to this page</span>
        </div>
        <div class="card-row top">
          <span class="card-label">Filter lists</span>
          <span class="card-value">
            <For each={s().lists} fallback={<span>None loaded</span>}>
              {(list) => <span>{list}</span>}
            </For>
          </span>
        </div>
      </section>
      {sessionNote(props.card.session)}
    </>
  );
}

const SECURITY_TITLES = {
  secure: "Connection is secure",
  mixed: "Connection is partly secure",
  not_secure: "Not secure",
  local: "Local page",
} as const;

function LockBody(props: { card: UiSiteCard; lock: LockCard }) {
  const l = () => props.lock;
  const [allNames, setAllNames] = createSignal(false);
  const [confirming, setConfirming] = createSignal(false);
  return (
    <>
      <header class="card-head">
        <span class="card-badge" classList={{ warn: l().connection.security === "not_secure" || l().connection.security === "mixed" }}>
          <Show when={l().connection.security === "secure"} fallback={<InsecureIcon />}>
            <SiteIcon />
          </Show>
        </span>
        <div class="card-title">
          <h2>{SECURITY_TITLES[l().connection.security]}</h2>
          <p class="card-site">{props.card.site}</p>
        </div>
      </header>
      <p class="card-summary" classList={{ warn: l().connection.security === "not_secure" }}>
        {l().connection.summary}
      </p>
      <section class="card-section">
        <h3>Connection</h3>
        <div class="card-row">
          <span class="card-label">Protocol</span>
          <span class="card-value">
            {l().connection.scheme}
            <Show when={l().connection.protocol}>{(p) => ` · ${p()}`}</Show>
            <Show when={l().connection.obsoleteProtocol}>
              <span class="card-tag warn">obsolete</span>
            </Show>
          </span>
        </div>
        <For each={l().connection.problems}>
          {(p) => (
            <p class="card-problem" classList={{ minor: p.minor }}>
              {p.text}
            </p>
          )}
        </For>
        <Show when={l().connection.mixedContent}>{(m) => <p class="card-problem minor">{m()}</p>}</Show>
      </section>
      <Show when={l().certificate}>
        {(c) => (
          <details class="card-section card-fold">
            <summary>
              <h3>Certificate details</h3>
            </summary>
            <div class="card-row top">
              <span class="card-label">Issued to</span>
              <span class="card-value">{c().subject}</span>
            </div>
            <div class="card-row top">
              <span class="card-label">Issued by</span>
              <span class="card-value">{c().issuer}</span>
            </div>
            <div class="card-row top">
              <span class="card-label">Validity</span>
              <span class="card-value">
                <span classList={{ "card-bad": c().expiredOrNotYet }}>{c().validity}</span>
                <span class="card-quiet">From {c().validFrom ?? "an unreadable date"}</span>
                <span class="card-quiet">Until {c().validUntil ?? "an unreadable date"}</span>
              </span>
            </div>
            <div class="card-row top">
              <span class="card-label">Names</span>
              <span class="card-value">
                <Show when={c().namesError === null} fallback={<span class="card-quiet">Could not be read: {c().namesError}</span>}>
                  <Show when={c().namesTotal > 0} fallback={<span class="card-quiet">None listed</span>}>
                    <span class="card-names">
                      <For each={allNames() ? c().names : c().names.slice(0, NAMES_SHOWN)}>{(n) => <span class="card-mono">{n}</span>}</For>
                    </span>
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
              </span>
            </div>
            <div class="card-row top">
              <span class="card-label">SHA-256</span>
              {/* Lines break between byte pairs only. */}
              <span class="card-value card-mono card-hash">
                <For each={c().sha256.split(":")}>
                  {(pair, i) => (
                    <>
                      {i() > 0 ? ":" : ""}
                      <wbr />
                      {pair}
                    </>
                  )}
                </For>
              </span>
            </div>
            <div class="card-row">
              <span class="card-label">Chain</span>
              <span class="card-value">{plural(c().chain, "certificate", "certificates")}</span>
            </div>
          </details>
        )}
      </Show>
      <Show when={l().cookies.state !== "none"}>
        <section class="card-section">
          <h3>
            Cookies
            <Show when={ready(l().cookies)}>{(c) => <span class="card-count">{c().total.toLocaleString("en")}</span>}</Show>
          </h3>
          <Switch>
            <Match when={l().cookies.state === "loading"}>
              <p class="card-quiet">Reading…</p>
            </Match>
            <Match when={failed(l().cookies)}>{(why) => <p class="card-problem">{why()}</p>}</Match>
            <Match when={ready(l().cookies)}>
              {(list) => (
                <Show when={list().cookies.length > 0} fallback={<p class="card-quiet">This site has no cookies in this session.</p>}>
                  <ul class="card-list cookies">
                    <For each={list().cookies}>
                      {(cookie) => (
                        <li class="cookie">
                          <span class="card-mono cookie-name">{cookie.name}</span>
                          <span class="cookie-meta">
                            {[
                              cookie.domain + cookie.path,
                              cookie.expires === null ? "session" : `until ${cookie.expires}`,
                              cookie.secure ? "Secure" : null,
                              cookie.httpOnly ? "HttpOnly" : null,
                              cookie.sameSite === "Unspecified" ? null : `SameSite=${cookie.sameSite}`,
                            ]
                              .filter((x) => x !== null)
                              .join(" · ")}
                          </span>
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
        </section>
      </Show>
      <Show when={l().storage.state !== "none"}>
        <section class="card-section">
          <h3>Storage</h3>
          <Switch>
            <Match when={l().storage.state === "loading"}>
              <p class="card-quiet">Reading…</p>
            </Match>
            <Match when={failed(l().storage)}>{(why) => <p class="card-problem">{why()}</p>}</Match>
            <Match when={ready(l().storage)}>
              {(use) => (
                <>
                  <div class="card-row">
                    <span class="card-label">In use</span>
                    <span class="card-value">{use().bytes > 0 ? formatBytes(use().bytes) : "Nothing stored"}</span>
                  </div>
                  <For each={use().parts}>
                    {(p) => (
                      <div class="card-row sub">
                        <span class="card-label">{p.what}</span>
                        <span class="card-value">{formatBytes(p.bytes)}</span>
                      </div>
                    )}
                  </For>
                </>
              )}
            </Match>
          </Switch>
        </section>
      </Show>
      <Show when={l().cookies.state !== "none"}>
        <section class="card-section">
          <h3>Permissions</h3>
          <Show when={l().permissions.length > 0} fallback={<p class="card-quiet">No requests from this site while the browser runs.</p>}>
            <For each={l().permissions}>
              {(p) => (
                <div class="card-row top">
                  <span class="card-label permission">{p.what.charAt(0).toUpperCase() + p.what.slice(1)}</span>
                  <span class="card-value" classList={{ "card-good": p.allowed }}>
                    {p.allowed ? "Allowed" : p.automatic ? "Denied without asking" : "Blocked"}
                  </span>
                </div>
              )}
            </For>
          </Show>
        </section>
      </Show>
      {sessionNote(props.card.session)}
      <Show when={l().canClear}>
        <footer class="card-foot">
          <Show
            when={confirming()}
            fallback={
              <>
                <Show when={l().cleared}>
                  <span class="card-quiet card-done">Site data cleared</span>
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
      dismiss(true, false);
    }
  };
  const onPointerDown = (e: PointerEvent) => {
    // A press on the surface around the card (its shadow) is never on the card's icon.
    if (untrack(shown) && !(e.target as Element | null)?.closest?.(".site-card")) dismiss(false, false);
  };
  // The focus left for another view: usually a press there, maybe on the card's icon.
  const onBlur = () => dismiss(false, true);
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
