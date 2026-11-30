// Windows this page opens with `window.open` (the top bar, the surface, the dock's
// header and splitter). Each shares this page's renderer process, so one script with one
// state draws into all their documents; a second UI page would start another process.

import { createEffect } from "solid-js";
import { DelegatedEvents, delegateEvents } from "solid-js/web";

/**
 * Opens the window `name` and prepares its document for this page to draw into: this
 * page's language and styles, `title`, Solid's event handling and `kind` as a class on
 * its body. Returns null if the browser did not let the window open (it does only
 * during a user gesture).
 */
export function openChildDocument(name: string, title: string, kind: string): Document | null {
  const win = window.open("", name);
  if (!win) return null;
  const doc = win.document;
  doc.documentElement.lang = document.documentElement.lang;
  doc.title = title;
  // The blank window inherits this page's Content-Security-Policy, which allows
  // exactly these style elements by hash; copies of them carry the same styles.
  for (const style of document.querySelectorAll("style")) doc.head.append(doc.importNode(style, true));
  // Solid listens for most events once per document; this is another document.
  delegateEvents([...DelegatedEvents], doc);
  doc.body.classList.add(kind);
  return doc;
}

/** Keeps class `name` on `doc`'s body while `on` is true, for the styles. */
export function bodyClass(doc: Document, name: string, on: () => boolean): void {
  createEffect(() => doc.body.classList.toggle(name, on()));
}
