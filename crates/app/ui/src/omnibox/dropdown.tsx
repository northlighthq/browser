// The top bar's suggestions, drawn on the surface over the page, below the address
// field. The browser sizes the surface to the list as it grows and shrinks; the page
// below never moves.

import { createEffect, type JSX, on, onCleanup, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { send } from "../bridge";
import { menuOpen } from "../menu/state";
import { current, endSurface, surfaceDoc } from "../surface";

/**
 * Draws `list` on the surface below `wrap` (the field) and keeps the surface placed
 * while `items` change; gives the surface back when it goes away.
 */
export function Dropdown(props: {
  wrap: HTMLElement;
  items: () => unknown[];
  list: (ref: (el: HTMLElement) => void) => JSX.Element;
}) {
  let list: HTMLElement | undefined;
  let observer: ResizeObserver | undefined;
  // Set when the dropdown goes away: a placement queued just before (the list changed
  // as it closed) must not ask for the surface again after the cleanup gave it back.
  let gone = false;
  const place = () => {
    if (!list || gone) return;
    const field = props.wrap.getBoundingClientRect();
    send({
      cmd: "place_dropdown",
      area: [Math.round(field.left), Math.round(field.bottom + 4), Math.round(field.width), Math.ceil(list.getBoundingClientRect().height)],
    });
  };
  const mount = () => surfaceDoc()?.getElementById("dropdown-layer") ?? undefined;
  // A menu on the surface made the suggestions wait; they come back when it closes.
  createEffect(on(menuOpen, (open) => open || place(), { defer: true }));
  // Placed again when the list changes. The resize observer below also follows changes
  // of its own, but it reports only while the surface draws, which it may not do while
  // put away outside the window (X11).
  createEffect(on(props.items, () => queueMicrotask(place)));
  createEffect(() => {
    const use = current();
    if (!list || !use?.dropdown) return;
    const at = use.panels[0];
    if (!at) return;
    list.style.setProperty("--menu-x", `${at.x}px`);
    list.style.setProperty("--menu-y", `${at.y}px`);
  });
  onCleanup(() => {
    gone = true;
    observer?.disconnect();
    send({ cmd: "place_dropdown", area: null });
    const use = current();
    if (use?.dropdown) endSurface(use.token, false);
  });
  return (
    <Show when={mount()}>
      {(layer) => (
        <Portal mount={layer()}>
          {props.list((el) => {
            list = el;
            el.style.setProperty("--dropdown-width", `${Math.round(props.wrap.getBoundingClientRect().width)}px`);
            // Created from the surface's own window: Chromium delivers resize
            // observations in the observing realm's frames, and this page may not draw
            // while the surface does.
            const Observer = (el.ownerDocument.defaultView as (Window & typeof globalThis) | null)?.ResizeObserver ?? ResizeObserver;
            observer = new Observer(place);
            observer.observe(el);
          })}
        </Portal>
      )}
    </Show>
  );
}
