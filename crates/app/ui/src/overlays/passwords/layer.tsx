// The login dropdown, drawn on the surface hanging from its field; every other password
// card asks in a sheet (sheets/passwords.tsx).
//
// The dropdown's rows change in place, and its size follows with an animation instead
// of a jump. The browser sizes the surface
// for what it is told, so the card's box and what it reports move in this order:
// - growing: report the new size first, and let the box grow once the browser has
//   placed it (the surface is big enough then);
// - shrinking: let the box shrink first, and report the smaller size once it has.
// The content is laid out at its final width inside the box, which clips it meanwhile.

import { createEffect, on, onCleanup, onMount, Show, untrack } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import type { UiPanel } from "../../bindings/UiPanel";
import type { UiSurface } from "../../bindings/UiSurface";
import { send } from "../../app/bridge";
import { current, layoutSize } from "../../layout/surface";
import { card as openCard, type Card, closing } from "./state";
import { DropdownBody } from "./dropdown";

/** The login dropdown, drawn on the surface; mounted once in its document. */
export function PasswordLayer(props: { doc: Document }) {
  // The open card if it is the dropdown (the others are sheets).
  type Dropdown = Card & { body: Extract<UiCard, { card: "dropdown" }> };
  const card = (): Dropdown | null => {
    const c = openCard();
    return c && !c.sheet && c.body.card === "dropdown" ? (c as Dropdown) : null;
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
  const report = (token: number, size: [number, number]) => {
    const key = `${token}:${size.join("x")}`;
    if (key === reported) return;
    reported = key;
    send({ cmd: "layout_password_card", token, size });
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
      report(c.token, target);
      return;
    }
    const { at } = p;
    if (target[0] <= at.width && target[1] <= at.height) {
      setBox(target);
      // Smaller than the surface: the surface follows once the box has shrunk.
      if (target[0] === at.width && target[1] === at.height) report(c.token, target);
    } else {
      // Bigger: the surface first, holding what is drawn now as well.
      report(c.token, [Math.max(target[0], drawn[0]), Math.max(target[1], drawn[1])]);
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
    if (target[0] < p.at.width || target[1] < p.at.height) report(c.token, target);
  };

  const Body = (p: { c: Dropdown }) => {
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
    // CSSOM properties are allowed by the page's Content-Security-Policy.
    createEffect(() => {
      if (el) el.style.setProperty("--field-width", `${Math.min(420, Math.max(240, p.c.body.field[2]))}px`);
    });
    return (
      <div
        ref={el}
        class="password-card dropdown"
        classList={{
          placed: current()?.token === p.c.token,
          closing: closing(),
        }}
        role="presentation"
        tabindex="-1"
        aria-label="Saved logins"
        onTransitionEnd={onResized}
      >
        <div ref={inner} class="password-card-body">
          <DropdownBody token={p.c.token} body={p.c.body} />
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
