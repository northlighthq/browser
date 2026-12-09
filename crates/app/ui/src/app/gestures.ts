// Sidebar gestures: the UI page recognises them and the browser runs whatever the user
// bound them to (`Command::Gesture`). Only the gesture and, when its action needs it,
// the clipboard's text are sent, never pointer positions or streams.

import type { Gesture } from "../bindings/Gesture";
import { send } from "./bridge";
import { pasteText } from "./clipboard";
import { ui } from "./store";

/** Longest clipboard text sent; matches `omnibox::MAX_CLIPBOARD_URL`, beyond which the
 * browser opens nothing from it anyway. */
const MAX_CLIPBOARD = 8 * 1024;

/** The clipboard's text (see `pasteText`), or `null` when it is refused or too long. */
function readClipboard(): string | null {
  const text = pasteText();
  return text !== null && text.length <= MAX_CLIPBOARD ? text : null;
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
  return target === e.currentTarget || target.classList.contains("tabs") || target.classList.contains("tabs-end");
}

/**
 * Recognises gestures on empty space from where each press started, not only where the
 * click lands: a middle press on a tab closes it, and a double-click on a tab's close
 * button removes the tab, so the release or the second click then lands on the space
 * the row left behind. Call `press` from the list's `mousedown` handler.
 */
export function emptySpaceClicks() {
  // Per button, whether its last press started on empty space; for a double-click,
  // whether both of its presses did.
  const started = new Map<number, boolean>();
  let firstEmpty = false;
  return {
    press(e: MouseEvent) {
      const empty = onEmptySpace(e);
      if (e.button === 0) {
        firstEmpty = e.detail <= 1 ? empty : firstEmpty && empty;
      }
      started.set(e.button, empty);
      return empty;
    },
    /** A middle click that started and ended on empty space. */
    middle(e: MouseEvent) {
      return e.button === 1 && started.get(1) === true && onEmptySpace(e);
    },
    /** A double-click whose presses and second click were all on empty space. */
    double(e: MouseEvent) {
      return e.button === 0 && firstEmpty && onEmptySpace(e);
    },
  };
}
