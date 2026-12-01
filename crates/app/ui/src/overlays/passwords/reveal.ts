// Saved passwords the user asked to see or copy, after a fresh unlock-method check.

import { createSignal } from "solid-js";
import type { UiRevealed } from "../../bindings/UiRevealed";
import { copyText } from "../../app/clipboard";

export const [revealed, setRevealed] = createSignal<{ id: string; password: string } | null>(null);
let revealTimer: ReturnType<typeof setTimeout> | undefined;

/** Shows a saved password for a while (after a fresh unlock-method check). */
export function onRevealed(message: UiRevealed) {
  setRevealed({ id: message.id, password: message.password });
  clearTimeout(revealTimer);
  revealTimer = setTimeout(() => setRevealed(null), Number(message.hideAfterMs));
}

declare global {
  // Called by the browser process as a user gesture: puts a saved password the user
  // asked to copy on the clipboard, or clears it (empty text). Nothing is kept here.
  var copySecret: (text: string) => void;
  var __copyAccepted: boolean | undefined;
}
globalThis.copySecret = (text: string) => {
  // For the end-to-end test: whether the last copy was accepted (never the text).
  globalThis.__copyAccepted = copyText(text);
};
