// Built-in widgets: cards that show live information at the top of the sidebar. They
// are examples of what user widgets will be able to show; user widgets themselves need
// a manifest format and a sandbox (they must never run in this page, which holds the
// browser bridge) and do not exist yet.

import { createEffect, createSignal, onCleanup, Show, type JSX } from "solid-js";
import { shownAddress } from "./address";
import type { UiTab } from "./bindings/UiTab";
import { send } from "./bridge";
import { MoonIcon, MutedIcon, SpeakerIcon, SunIcon } from "./icons";

/** A widget's frame: every widget is a card with the same shape and motion. */
export function Widget(props: { label: string; class?: string; children: JSX.Element }) {
  return (
    <section class={`widget ${props.class ?? ""}`} aria-label={props.label}>
      {props.children}
    </section>
  );
}

/** A signal with the current time, updated every `ms` milliseconds. */
function now(ms: number) {
  const [time, setTime] = createSignal(new Date());
  const timer = setInterval(() => setTime(new Date()), ms);
  onCleanup(() => clearInterval(timer));
  return time;
}

/** Part of the day for an hour (0-23); picks the clock card's sky. */
export function partOfDay(hour: number): "dawn" | "day" | "dusk" | "night" {
  if (hour >= 6 && hour < 9) return "dawn";
  if (hour >= 9 && hour < 18) return "day";
  if (hour >= 18 && hour < 21) return "dusk";
  return "night";
}

/** Time and date on a sky that follows the time of day. */
export function ClockWidget() {
  const time = now(1000);
  const part = () => partOfDay(time().getHours());
  return (
    <Widget label="Clock" class={`clock sky-${part()}`}>
      <span class="widget-icon" aria-hidden="true">
        <Show when={part() === "night"} fallback={<SunIcon />}>
          <MoonIcon />
        </Show>
      </span>
      <span class="clock-time">{time().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span>
      <span class="clock-date">{time().toLocaleDateString([], { weekday: "long", day: "numeric", month: "short" })}</span>
    </Widget>
  );
}

/** Formats a duration in seconds as `3 h 12 min`, `12 min` or `< 1 min`. */
export function formatUptime(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  if (minutes < 1) return "< 1 min";
  const hours = Math.floor(minutes / 60);
  return hours > 0 ? `${hours} h ${minutes % 60} min` : `${minutes} min`;
}

/** Ring circumference for the session card (radius 15 in a 36x36 box). */
const RING = 2 * Math.PI * 15;

/** Tabs asleep as a ring, and how long the browser has been open. The UI page loads
 *  once at startup and never reloads, so its own clock measures the session. */
export function SessionWidget(props: { tabs: readonly UiTab[] }) {
  const time = now(30_000);
  const sleeping = () => props.tabs.filter((t) => t.sleeping).length;
  let ring!: SVGCircleElement;
  // The ring is drawn through a CSSOM property: the CSP forbids inline style attributes.
  createEffect(() => {
    const share = props.tabs.length ? sleeping() / props.tabs.length : 0;
    ring.style.setProperty("--dash", `${(share * RING).toFixed(1)} ${RING.toFixed(1)}`);
  });
  return (
    <Widget label="Session" class="session">
      <svg
        class="ring"
        width="36"
        height="36"
        viewBox="0 0 36 36"
        role="img"
        aria-label={`${sleeping()} of ${props.tabs.length} tabs asleep`}
      >
        <circle class="ring-track" cx="18" cy="18" r="15" />
        <circle ref={ring} class="ring-value" cx="18" cy="18" r="15" />
        <text x="18" y="22" text-anchor="middle" class="ring-text">
          {sleeping()}
        </text>
      </svg>
      <span class="session-text">
        <span class="widget-value">asleep</span>
        <span class="widget-caption">open {formatUptime((time().getTime() - performance.timeOrigin) / 1000)}</span>
      </span>
    </Widget>
  );
}

/** What is playing: the first tab with sound, with its favicon, a jump to it and mute. */
export function MediaWidget(props: { tabs: readonly UiTab[]; active: number | null }) {
  const playing = () => props.tabs.find((t) => t.audible || t.muted);
  return (
    <Show when={playing()}>
      {(tab) => (
        <Widget label="Now playing" class="media">
          <button class="media-main" data-tab={tab().id} title="Go to this tab" onClick={() => send({ cmd: "activate", id: tab().id, focus: true })}>
            <span class="media-art">
              <Show when={tab().favicon?.startsWith("data:image/png;base64,") && tab().favicon} fallback={<SpeakerIcon />}>
                {(src) => <img alt="" src={src()} />}
              </Show>
            </span>
            <span class="media-text">
              <span class="media-label">Now playing</span>
              <span class="media-title">{tab().title || shownAddress(tab().url, false)}</span>
            </span>
            <span class="media-bars" classList={{ paused: tab().muted }} aria-hidden="true">
              <span />
              <span />
              <span />
              <span />
            </span>
          </button>
          <button
            class="icon small"
            title={tab().muted ? "Unmute" : "Mute"}
            aria-label={tab().muted ? "Unmute" : "Mute"}
            onClick={() => send({ cmd: "set_muted", id: tab().id, muted: !tab().muted })}
          >
            <Show when={tab().muted} fallback={<SpeakerIcon />}>
              <MutedIcon />
            </Show>
          </button>
        </Widget>
      )}
    </Show>
  );
}
