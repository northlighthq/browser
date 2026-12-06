// The compact sidebar peeks: while the pointer rests on it, the browser shows it wide
// over the pages (only its overlay widens, the pages keep their place and size), and
// compact again once the pointer leaves it. A menu opened from it keeps it wide until
// the menu closes, so the menu stays next to the row it was opened from, and a notice
// waiting in it keeps it wide until the notice is gone (`holdPeekWhile`).

import { createEffect, createRoot, createSignal, on } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { menuOpen } from "../overlays/menu/state";

/** How long the pointer rests on the compact sidebar before it peeks, so that crossing
 *  it on the way to the window's edge does not. */
const REST_MS = 150;

let rest: number | undefined;
/** The pointer is over the UI page's view. */
let inside = false;

const peek = (on: boolean) => send({ cmd: "peek_sidebar", peek: on });

/** Something in the sidebar keeps it peeking whatever the pointer does. */
const [held, setHeld] = createSignal(false);

/**
 * Keeps the compact sidebar peeking while `need` is true (a notice waits in it), and
 * lets it go back once it is false and neither the pointer nor a menu holds it.
 */
export function holdPeekWhile(need: () => boolean) {
  createEffect(() => {
    const hold = need() && ui.compact && !ui.settingsOpen;
    setHeld(hold);
    if (hold && !ui.sidebarPeek) peek(true);
    else if (!hold && ui.sidebarPeek && !inside && !menuOpen()) peek(false);
  });
}

/** Asks the browser to peek the compact sidebar while the pointer rests on it. */
export function watchPeek() {
  const root = document.documentElement;
  root.addEventListener("mouseenter", () => {
    inside = true;
    if (!ui.compact || ui.settingsOpen || ui.sidebarPeek) return;
    clearTimeout(rest);
    rest = window.setTimeout(() => inside && peek(true), REST_MS);
  });
  root.addEventListener("mouseleave", () => {
    inside = false;
    clearTimeout(rest);
    if (ui.sidebarPeek && !menuOpen() && !held()) peek(false);
  });
  createRoot(() =>
    createEffect(
      on(
        menuOpen,
        (open) => {
          if (!open && !inside && ui.sidebarPeek && !held()) peek(false);
        },
        { defer: true },
      ),
    ),
  );
}
