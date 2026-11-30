// The surface: a window this page opens once with `window.open`, which the browser
// keeps in an overlay over its window, hidden until a menu or a dropdown is shown on it.

import type { JSX } from "solid-js";
import { DelegatedEvents, delegateEvents, render } from "solid-js/web";

declare global {
  // Called by the browser process (`ensure_surface` in shell.rs) as a user gesture.
  var openSurface: () => boolean;
}

/** The window name the browser accepts for it; `SURFACE_NAME` in shell.rs. */
const SURFACE_NAME = "browser-surface";

export function mountSurface(content: (doc: Document) => JSX.Element) {
  let opened = false;
  globalThis.openSurface = () => {
    if (opened) return true;
    const win = window.open("", SURFACE_NAME);
    if (!win) return false;
    opened = true;
    const doc = win.document;
    doc.documentElement.lang = document.documentElement.lang;
    doc.title = "Browser surface";
    for (const style of document.querySelectorAll("style")) doc.head.append(doc.importNode(style, true));
    delegateEvents([...DelegatedEvents], doc);
    doc.body.classList.add("surface");
    render(() => content(doc), doc.body);
    return true;
  };
}
