// The address bar's controls around the field: the site's lock (or the insecure mark),
// the page's zoom, the mark of plugins changing the page, and the blocking shield. The
// lock, the plugins' mark and the shield open the site cards (sitecard/), anchored to
// the control's visible icon; the plugins' mark opens the lock card, which lists them.

import { Show } from "solid-js";
import { addressKind } from "../app/address";
import { send } from "../app/bridge";
import { InsecureIcon, PuzzleIcon, ShieldFillIcon, SiteIcon } from "../components/icons";
import { openCard, openSiteCard, pressSiteIcon } from "../overlays/sitecard/state";
import { ui } from "../app/store";

/**
 * A press on an address-bar icon leaves the keyboard focus where it is: focused, the
 * icon would put the bar in its focused look (`:focus-within`) whenever the UI view
 * got the focus back, and the card it opens takes the focus anyway.
 */
const keepFocus = (e: MouseEvent) => e.preventDefault();
/** The visible icon of an address-bar control, which its card is anchored to. */
const faceOf = (control: HTMLElement): HTMLElement => control.querySelector<HTMLElement>(".icon-face") ?? control;

/**
 * The lock: the connection, certificate and site data card. The control reaches from
 * the bar's start to the field's text; only the icon (its face) highlights, and the
 * card is anchored to the face. `bar`: the address bar is in the top bar.
 */
export function SiteButton(props: { bar: boolean }) {
  return (
    <button
      class="site-button"
      classList={{ open: openCard() === "lock", insecure: addressKind(ui.url, false) === "insecure" }}
      title="Connection, certificate and site data"
      aria-label={addressKind(ui.url, false) === "secure" ? "Connection is encrypted; show details" : "Connection is not secure; show details"}
      aria-haspopup="dialog"
      aria-expanded={openCard() === "lock"}
      onMouseDown={(e) => {
        keepFocus(e);
        pressSiteIcon("lock");
      }}
      onClick={(e) => openSiteCard("lock", faceOf(e.currentTarget), props.bar)}
    >
      <span class="icon-face">
        <Show when={addressKind(ui.url, false) === "secure"} fallback={<InsecureIcon />}>
          <SiteIcon />
        </Show>
      </span>
    </button>
  );
}

/** The page's zoom when it is not 100 %; a click resets it. */
export function ZoomButton() {
  return (
    <button
      class="zoom"
      title="Reset zoom (Ctrl+0)"
      aria-label={`Zoom ${ui.zoom}%, reset`}
      onClick={(e) => {
        e.preventDefault();
        send({ cmd: "zoom_reset" });
      }}
    >
      {ui.zoom}%
    </button>
  );
}

/**
 * Plugins changing the page (their scripts, styles, lists or rules): drawn by the
 * browser, never by a plugin, whenever one acts here. Opens the lock card, whose
 * "Plugins on this page" lists them with "Pause on this site".
 */
export function PluginsButton(props: { bar: boolean }) {
  const label = () => `${ui.pagePlugins} ${ui.pagePlugins === 1 ? "plugin changes" : "plugins change"} this page`;
  return (
    <button
      class="page-plugins"
      classList={{ open: openCard() === "lock" }}
      title={`${label()}; show which, or pause them on this site`}
      aria-label={`${label()}; show which`}
      aria-haspopup="dialog"
      aria-expanded={openCard() === "lock"}
      onMouseDown={(e) => {
        keepFocus(e);
        pressSiteIcon("lock");
      }}
      onClick={(e) => openSiteCard("lock", faceOf(e.currentTarget), props.bar)}
    >
      <span class="icon-face">
        <PuzzleIcon size={14} />
        <Show when={ui.pagePlugins > 1}>
          <span class="page-plugins-count">{ui.pagePlugins > 9 ? "9+" : ui.pagePlugins}</span>
        </Show>
      </span>
    </button>
  );
}

/** Requests blocked on the page, or the site's exception; opens the shield card. */
export function ShieldButton(props: { bar: boolean }) {
  return (
    <button
      class="shield"
      classList={{ allowed: ui.shield.allowed, open: openCard() === "shield" }}
      title={
        ui.shield.allowed
          ? "Ads are allowed on this site until the browser closes"
          : `${ui.shield.blocked} ${ui.shield.blocked === 1 ? "request" : "requests"} blocked on this page`
      }
      aria-label={ui.shield.allowed ? "Ads allowed on this site; show blocking" : `${ui.shield.blocked} blocked; show blocking on this site`}
      aria-haspopup="dialog"
      aria-expanded={openCard() === "shield"}
      onMouseDown={(e) => {
        keepFocus(e);
        pressSiteIcon("shield");
      }}
      onClick={(e) => openSiteCard("shield", faceOf(e.currentTarget), props.bar)}
    >
      {/* The control reaches from the icon to the bar's end; only the face highlights. */}
      <span class="icon-face">
        <ShieldFillIcon />
        <Show when={!ui.shield.allowed && ui.shield.blocked > 0}>
          <span class="shield-count">{ui.shield.blocked > 999 ? "999+" : ui.shield.blocked}</span>
        </Show>
      </span>
    </button>
  );
}
