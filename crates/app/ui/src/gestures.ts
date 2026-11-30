// Sidebar gestures: the UI page recognises them and the browser runs whatever the user
// bound them to (`Command::Gesture`). Only the gesture and, when its action needs it,
// the clipboard's text are sent, never pointer positions or streams.

import type { Gesture } from "./bindings/Gesture";
import { send } from "./bridge";
import { ui } from "./store";

/** Longest clipboard text sent; matches `omnibox::MAX_CLIPBOARD_URL`, beyond which the
 * browser opens nothing from it anyway. */
const MAX_CLIPBOARD = 8 * 1024;

/**
 * The clipboard's text (not the primary selection), or `null`.
 *
 * This page is a data: URL, not a secure context, so the asynchronous Clipboard API is
 * missing; the browser allows this page alone `execCommand("paste")`, and Chromium hands
 * over the clipboard only while the page handles the user's own input. Call it from an
 * input event handler, never later.
 */
function readClipboard(): string | null {
  // Set by the paste event, which `execCommand` dispatches synchronously.
  const got: { text: string | null } = { text: null };
  const onPaste = (e: ClipboardEvent) => {
    got.text = e.clipboardData?.getData("text/plain") ?? null;
    // Nothing is inserted, whatever has the focus.
    e.preventDefault();
    e.stopImmediatePropagation();
  };
  document.addEventListener("paste", onPaste, { capture: true });
  try {
    document.execCommand("paste");
  } finally {
    document.removeEventListener("paste", onPaste, { capture: true });
  }
  return got.text !== null && got.text.length <= MAX_CLIPBOARD ? got.text : null;
}

/** Sends a gesture, reading the clipboard only if its action uses it. */
export function runGesture(gesture: Gesture) {
  const action = ui.gestures.find((g) => g.gesture === gesture)?.action ?? null;
  const clipboard = action === "open_tab_from_clipboard" ? readClipboard() : null;
  send({ cmd: "gesture", gesture, clipboard });
}

/** Whether a pointer event hit empty space in the tab list, not a tab or a header. */
export function onEmptySpace(e: MouseEvent): boolean {
  const target = e.target as Element;
  return target === e.currentTarget || target.classList.contains("tabs");
}
