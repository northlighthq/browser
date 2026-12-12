// Site cards: the shield card (what blocking did on this page) and the lock card (the
// connection, the certificate and the data the site keeps), opened from the address
// bar's icons. Like the menus they are drawn on the surface over the window
// (surface.tsx): the browser gathers what a card shows (`UiSiteCard`), this page draws
// it out of sight and reports its size, the browser places it below its icon and
// sizes the surface once, and the card springs open from the icon.
//
// What a card shows is browsing data. It is kept only while the card is open and
// dropped when it closes; it never holds a cookie value or a full URL.

import { createSignal, untrack } from "solid-js";
import type { CardKind } from "../../bindings/CardKind";
import type { UiCardRef } from "../../bindings/UiCardRef";
import type { UiSiteCard } from "../../bindings/UiSiteCard";
import { send } from "../../app/bridge";
import { ui } from "../../app/store";
import { endSurface } from "../../layout/surface";
import { MOTION } from "../../app/motion";

declare global {
  // The open card's contents, read by the end-to-end tests through DevTools (which
  // check that no cookie value ever reaches this page).
  var siteCard: UiSiteCard | undefined;
}

/** How long a card's closing animation runs, in ms; matches styles/sitecard.css. */
const CARD_CLOSE_MS = MOTION.exit;

export const [data, setData] = createSignal<UiSiteCard | null>(null);
/** The card on the surface, while it is drawn (closing included). */
export const [shown, setShown] = createSignal<UiCardRef | null>(null);
export const [closing, setClosing] = createSignal(false);
/** Cards this page closed itself, ignored while the browser still lists them. */
export let closedHere = -1;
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

/**
 * Where `el` rests, in whole DIP. Its own scale is taken out: a pressed icon shrinks
 * about its centre (omnibox.css), and a press held over a frame or more gave the card
 * another anchor than a quick one. Each edge is rounded, so the centre stays within
 * half a DIP of the element's (`surface::place_card` keeps its margin from all of them).
 */
const rect = (el: Element): [number, number, number, number] => {
  const r = el.getBoundingClientRect();
  const transform = el.ownerDocument.defaultView?.getComputedStyle(el).transform ?? "none";
  const scale = new DOMMatrixReadOnly(transform === "none" ? undefined : transform);
  const width = r.width / (Math.abs(scale.a) || 1);
  const height = r.height / (Math.abs(scale.d) || 1);
  const left = r.left + (r.width - width) / 2;
  const top = r.top + (r.height - height) / 2;
  const x = Math.round(left);
  const y = Math.round(top);
  return [x, y, Math.round(left + width) - x, Math.round(top + height) - y];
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
  requestCard(kind, icon, topBar);
}

/**
 * Opens the lock card from `icon` for the escape chord: never a toggle, so the chord
 * always ends with the card on screen. The browser marks it as the chord's.
 */
export function openEscapeCard(icon: Element, topBar: boolean) {
  pressedOpen = null;
  requestCard("lock", icon, topBar);
}

function requestCard(kind: CardKind, icon: Element, topBar: boolean) {
  send({
    cmd: "open_site_card",
    card: kind,
    anchor: rect(icon),
    field: rect(icon.closest(".omnibox") ?? icon),
    top_bar: topBar,
  });
}

export function finish() {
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
export function dismiss(refocus: boolean) {
  const card = untrack(shown);
  if (!card || untrack(closing)) return;
  finish();
  send({ cmd: "close_site_card", card: card.token, refocus });
}
