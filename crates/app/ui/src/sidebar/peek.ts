// The compact sidebar peeks: while the pointer rests on it, the browser shows it wide
// over the pages (only its overlay widens, the pages keep their place and size), and
// compact again once the pointer leaves it. A menu opened from it keeps it wide until
// the menu closes, so the menu stays next to the row it was opened from.

import { createEffect, createRoot, on } from "solid-js";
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
    if (ui.sidebarPeek && !menuOpen()) peek(false);
  });
  createRoot(() =>
    createEffect(
      on(
        menuOpen,
        (open) => {
          if (!open && !inside && ui.sidebarPeek) peek(false);
        },
        { defer: true },
      ),
    ),
  );
}
