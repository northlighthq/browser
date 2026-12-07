// The open site card, drawn on the surface over the window.

import { createEffect, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { UiSiteCard } from "../../bindings/UiSiteCard";
import { send } from "../../app/bridge";
import { ui } from "../../app/store";
import { current, endSurface, placePanel, sizeReporter, visible } from "../../layout/surface";
import { closedHere, closing, data, dismiss, finish, setClosing, setData, setShown, shown } from "./state";
import { ShieldBody } from "./shield";
import { LockBody } from "./lock";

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
  let scroll: HTMLDivElement | undefined;
  let observer: ResizeObserver | undefined;
  let edgeObserver: ResizeObserver | undefined;

  // More below the scroll area's edge (a window too short for the card): its foot is
  // marked until the end is scrolled to.
  const markEdge = () => {
    if (!el || !scroll) return;
    el.toggleAttribute("data-more", scroll.scrollTop + scroll.clientHeight < scroll.scrollHeight - 1);
  };
  // The scroll area and its sections, whose folds change what it holds without
  // resizing the card once it is as tall as it may be.
  const watchEdge = () => {
    if (!edgeObserver || !scroll) return;
    edgeObserver.disconnect();
    edgeObserver.observe(scroll);
    for (const section of scroll.children) edgeObserver.observe(section);
    markEdge();
  };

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

  const report = sizeReporter((token, size) => send({ cmd: "layout_site_card", card: token, size }));
  const layout = () => {
    const card = untrack(shown);
    if (!el || !card || untrack(closing)) return;
    report(el, card.token);
  };

  // Placed by the browser; CSSOM properties are allowed by the page's
  // Content-Security-Policy. The card springs open from its icon.
  createEffect(() => {
    const use = current();
    const card = shown();
    const d = data();
    if (!el || !use || !card || use.token !== card.token || !d) return;
    const at = placePanel(el, use);
    if (!at) return;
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
      // frames (see omnibox/dropdown.tsx).
      queueMicrotask(layout);
      observer = new win.ResizeObserver(layout);
      if (el) observer.observe(el);
      edgeObserver = new win.ResizeObserver(markEdge);
      queueMicrotask(watchEdge);
    });
    createEffect(
      on(
        data,
        () => {
          queueMicrotask(layout);
          queueMicrotask(watchEdge);
        },
        { defer: true },
      ),
    );
    onCleanup(() => {
      observer?.disconnect();
      edgeObserver?.disconnect();
    });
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
        <div
          class="site-card-scroll"
          ref={(s) => {
            scroll = s;
            s.style.setProperty("max-height", `${cardProps.card.maxHeight}px`);
          }}
          onScroll={markEdge}
        >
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
