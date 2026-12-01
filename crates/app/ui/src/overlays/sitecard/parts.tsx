// Pieces the site cards share: figures that count up, folding sections, the verdict.

import { createEffect, createSignal, type JSX, Match, onCleanup, Show, Switch, untrack } from "solid-js";
import type { CardSession } from "../../bindings/CardSession";
import type { Pending } from "../../bindings/Pending";
import { BoxIcon, ChevronRightIcon, IncognitoIcon } from "../../components/icons";
import { visible } from "../../layout/surface";

export const ready = <T,>(p: Pending<T>): T | null => (p.state === "ready" ? p.value : null);
export const failed = <T,>(p: Pending<T>): string | null => (p.state === "failed" ? p.value : null);
const reducedMotion = () => globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

/**
 * A number that counts up from zero when the card appears. Its final text is laid out
 * (invisibly) in the same cell, so its width never changes while it counts and the card
 * keeps the size it was placed with.
 */
export function CountUp(props: { value: number; format?: ((n: number) => string) | undefined }) {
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
export function Stat(props: { value: number; label: string; format?: ((n: number) => string) | undefined; tone?: "warn" | "bad" | undefined }) {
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
export function StatText(props: { value: string; label: string; tone?: "warn" | "bad" | undefined }) {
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
export function Fold(props: { id: string; title: string; folded: boolean; summary?: JSX.Element; plugin?: string | null; children: JSX.Element }) {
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
export function Hero(props: { icon: JSX.Element; title: string; site: string; session: CardSession; note?: string }) {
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

export const sessionNote = (session: CardSession) =>
  session.kind === "private"
    ? "This private tab's cookies and storage are its own and end with its session."
    : session.kind === "container"
      ? `The container “${session.name}” keeps its own cookies and storage.`
      : null;
