// Pieces the site cards share: figures, folding sections, the verdict.

import { createSignal, type JSX, Match, Show, Switch } from "solid-js";
import type { CardSession } from "../../bindings/CardSession";
import type { Pending } from "../../bindings/Pending";
import { BoxIcon, ChevronRightIcon, IncognitoIcon } from "../../components/icons";

export const ready = <T,>(p: Pending<T>): T | null => (p.state === "ready" ? p.value : null);
export const failed = <T,>(p: Pending<T>): string | null => (p.state === "failed" ? p.value : null);

/** A number as the cards show it. */
export function Count(props: { value: number; format?: ((n: number) => string) | undefined }) {
  return <>{(props.format ?? ((x: number) => x.toLocaleString("en")))(props.value)}</>;
}

/** A summary figure under the card's verdict. */
export function Stat(props: { value: number; label: string; format?: ((n: number) => string) | undefined; tone?: "warn" | "bad" | undefined }) {
  return (
    <div class="card-stat" classList={{ warn: props.tone === "warn", bad: props.tone === "bad" }}>
      <span class="card-stat-value">
        <Count value={props.value} format={props.format} />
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

/**
 * A section that folds: its header shows a summary, its body slides in when opened.
 * `empty`: nothing to unfold, so only the header shows, in a row that does not fold.
 */
export function Fold(props: { id: string; title: string; folded: boolean; summary?: JSX.Element; plugin?: string | null; empty?: boolean; children: JSX.Element }) {
  const [open, setOpen] = createSignal(!(folds.get(props.id) ?? props.folded));
  const toggle = () => {
    const next = !open();
    folds.set(props.id, !next);
    setOpen(next);
  };
  const still = (
    <section class="card-section" data-section={props.id}>
      <div class="card-fold still">
        <span class="card-fold-title">{props.title}</span>
        <span class="card-fold-summary">{props.summary}</span>
      </div>
    </section>
  );
  return (
    <Show when={!props.empty} fallback={still}>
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
    </Show>
  );
}

/** The verdict at the top of a card: one line, in the card's accent when it warns. */
export function Hero(props: { title: string; site: string; session: CardSession; note?: string }) {
  return (
    <header class="card-hero">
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
