// Menu actions this page carries out itself (renaming in place, closing a tab with its
// animation), which come back from the browser as "perform" messages, and copying.

import type { MenuTarget } from "../bindings/MenuTarget";

type Performer = (target: MenuTarget | null, value: string | null) => void;
const performers = new Map<string, Performer>();

/** Registers what this page does for a menu action it carries out itself. */
export function onPerform(action: string, run: Performer) {
  performers.set(action, run);
}

export function perform(action: string, target: MenuTarget | null, value: string | null) {
  const run = performers.get(action);
  if (run) run(target, value);
  else console.error(`no handler for menu action ${action}`);
}

/**
 * Puts `text` on the clipboard. The browser allows this page (and no web page) to copy
 * without a click of its own, so menu entries chosen in a native menu can copy too.
 */
export function copyText(text: string) {
  const onCopy = (e: ClipboardEvent) => {
    e.clipboardData?.setData("text/plain", text);
    e.preventDefault();
  };
  document.addEventListener("copy", onCopy, true);
  const copied = document.execCommand("copy");
  document.removeEventListener("copy", onCopy, true);
  if (!copied) console.error("cannot copy: the clipboard refused");
}
