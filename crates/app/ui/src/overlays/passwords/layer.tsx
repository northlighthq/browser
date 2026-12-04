// The open password card, drawn on the surface over the window like the site cards.
//
// A card changes in place from one step to the next (the save card asking to protect
// the passwords, the dropdown's unlock row opening into the unlock card and back), and
// its size follows with an animation instead of a jump. The browser sizes the surface
// for what it is told, so the card's box and what it reports move in this order:
// - growing: report the new size first, and let the box grow once the browser has
//   placed it (the surface is big enough then);
// - shrinking: let the box shrink first, and report the smaller size once it has.
// The content is laid out at its final width inside the box, which clips it meanwhile.

import { createEffect, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import type { UiPanel } from "../../bindings/UiPanel";
import type { UiSurface } from "../../bindings/UiSurface";
import { send } from "../../app/bridge";
import { topBarDoc } from "../../layout/topbar";
import { current, layoutSize, visible } from "../../layout/surface";
import { act, card as openCard, type Card, closing } from "./state";
import { VaultBody } from "./vault";
import { SaveBody } from "./save";
import { DropdownBody } from "./dropdown";
import { SavedBody } from "./saved";

const vaultOf = (b: UiCard) => (b.card === "vault" ? b : null);
const saveOf = (b: UiCard) => (b.card === "save" ? b : null);
const dropdownOf = (b: UiCard) => (b.card === "dropdown" ? b : null);
const savedOf = (b: UiCard) => (b.card === "saved" ? b : null);

type Rect = [number, number, number, number];

/** The address field a save card hangs from, in its document, and whether that is the top bar's. */
function addressField(): { rect: Rect; topBar: boolean } | null {
  for (const [doc, topBar] of [
    [document, false],
    [topBarDoc(), true],
  ] as const) {
    const field = doc?.querySelector<HTMLElement>(".omnibox");
    if (!field || field.getClientRects().length === 0) continue;
    const r = field.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) continue;
    return { rect: [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)], topBar };
  }
  return null;
}

/** The open password card, drawn on the surface; mounted once in its document. */
export function PasswordLayer(props: { doc: Document }) {
  // The open card if it is on the surface (one in a sheet is the sidebar's).
  const card = () => {
    const c = openCard();
    return c && !c.sheet ? c : null;
  };
  const doc = props.doc;
  const win = doc.defaultView as Window & typeof globalThis;
  let layer: HTMLDivElement | undefined;
  let el: HTMLDivElement | undefined;
  let inner: HTMLDivElement | undefined;
  let observer: ResizeObserver | undefined;

  // The panel the browser placed for the open card, if it has.
  const placed = (): { use: UiSurface; at: UiPanel } | null => {
    const use = current();
    const c = card();
    const at = use?.panels[0];
    return use && c && at && use.token === c.token ? { use, at } : null;
  };

  // What was last reported, per token: the browser places the card whenever it gets one.
  let reported = "";
  const report = (token: number, size: [number, number], body: UiCard) => {
    const field = body.card === "save" ? addressField() : null;
    const key = `${token}:${size.join("x")}:${field?.rect.join(",") ?? ""}`;
    if (key === reported) return;
    reported = key;
    send({ cmd: "layout_password_card", token, size, field: field?.rect ?? null, top_bar: field?.topBar ?? false });
  };

  // The size the card's content needs, and the size its box is drawn at.
  let target: [number, number] = [0, 0];
  let drawn: [number, number] | null = null;
  const setBox = (size: [number, number]) => {
    drawn = size;
    // CSSOM properties are allowed by the page's Content-Security-Policy.
    el?.style.setProperty("--card-w", `${size[0]}px`);
    el?.style.setProperty("--card-h", `${size[1]}px`);
    if (el) el.dataset.target = target.join("x");
  };

  /** Measures the content and moves the box and the report towards it (see the top). */
  const layout = () => {
    const c = untrack(card);
    if (!el || !inner || !c || untrack(closing)) return;
    target = layoutSize(inner);
    const p = untrack(placed);
    if (!drawn || !p) {
      setBox(target);
      report(c.token, target, c.body);
      return;
    }
    const { at } = p;
    if (target[0] <= at.width && target[1] <= at.height) {
      setBox(target);
      // Smaller than the surface: the surface follows once the box has shrunk.
      if (target[0] === at.width && target[1] === at.height) report(c.token, target, c.body);
    } else {
      // Bigger: the surface first, holding what is drawn now as well.
      report(c.token, [Math.max(target[0], drawn[0]), Math.max(target[1], drawn[1])], c.body);
    }
  };

  // Placed by the browser: the card's corner on the surface, and the side it grows from.
  createEffect(() => {
    const p = placed();
    if (!el || !layer || !p) return;
    const { use, at } = p;
    layer.style.setProperty("--cover-w", `${use.width}px`);
    layer.style.setProperty("--cover-h", `${use.height}px`);
    el.style.setProperty("--menu-x", `${at.x}px`);
    el.style.setProperty("--menu-y", `${at.y}px`);
    el.style.setProperty("--menu-right", `${use.width - at.x - at.width}px`);
    el.style.setProperty("--menu-bottom", `${use.height - at.y - at.height}px`);
    el.style.setProperty("--origin", `${at.fromBottom ? "bottom" : "top"} ${at.fromRight ? "right" : "left"}`);
    el.classList.toggle("up", at.fromBottom);
    el.classList.toggle("end", at.fromRight);
    // A size that waited for the surface to grow.
    if (drawn && (drawn[0] !== target[0] || drawn[1] !== target[1]) && target[0] <= at.width && target[1] <= at.height) setBox(target);
  });

  // The box reached its size: a smaller surface follows.
  const onResized = (e: TransitionEvent) => {
    if (e.target !== el || (e.propertyName !== "height" && e.propertyName !== "width")) return;
    const c = untrack(card);
    const p = untrack(placed);
    if (!c || !p || untrack(closing)) return;
    if (target[0] < p.at.width || target[1] < p.at.height) report(c.token, target, c.body);
  };

  // Cards take the keyboard; the dropdown and a confirmation leave it in the page.
  createEffect(() => {
    const c = card();
    const kind = c?.body.card;
    if (visible() && c && kind !== "dropdown" && kind !== "saved" && current()?.token === c.token) {
      // A text field or the main button; never a method row, which would look chosen.
      const field = inner?.querySelector<HTMLElement>("input:not([disabled]), .button.primary:not([disabled])");
      if (!el?.contains(doc.activeElement) || doc.activeElement === el) (field ?? el)?.focus({ preventScroll: true });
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
      drawn = null;
      reported = "";
      queueMicrotask(layout);
      // Created from the surface's own window: Chromium delivers observations in the
      // observing realm's frames (see omnibox/dropdown.tsx).
      observer = new win.ResizeObserver(layout);
      if (inner) observer.observe(inner);
    });
    onCleanup(() => observer?.disconnect());
    createEffect(on(() => p.c.body, () => queueMicrotask(layout), { defer: true }));
    const kind = () => p.c.body.card;
    // CSSOM properties are allowed by the page's Content-Security-Policy.
    createEffect(() => {
      const body = p.c.body;
      if (el && body.card === "dropdown") el.style.setProperty("--field-width", `${Math.min(420, Math.max(240, body.field[2]))}px`);
    });
    return (
      <div
        ref={el}
        class="password-card"
        classList={{
          dropdown: kind() === "dropdown",
          toast: kind() === "saved",
          placed: current()?.token === p.c.token,
          closing: closing(),
        }}
        role={kind() === "dropdown" ? "presentation" : kind() === "saved" ? "status" : "dialog"}
        tabindex="-1"
        aria-label={kind() === "save" ? "Save password" : kind() === "dropdown" ? "Saved logins" : kind() === "saved" ? "Password saved" : "Saved passwords"}
        onTransitionEnd={onResized}
      >
        <div ref={inner} class="password-card-body">
          <Switch>
            <Match when={vaultOf(p.c.body)}>{(b) => <VaultBody token={p.c.token} body={b()} />}</Match>
            <Match when={saveOf(p.c.body)}>{(b) => <SaveBody token={p.c.token} body={b()} />}</Match>
            <Match when={dropdownOf(p.c.body)}>{(b) => <DropdownBody token={p.c.token} body={b()} />}</Match>
            <Match when={savedOf(p.c.body)}>{(b) => <SavedBody token={p.c.token} body={b()} />}</Match>
          </Switch>
        </div>
      </div>
    );
  };
  return (
    <div ref={layer} class="password-layer">
      <Show when={card()?.token} keyed>
        {(token) => <Show when={card()?.token === token && card()}>{(c) => <Body c={c()} />}</Show>}
      </Show>
    </div>
  );
}
