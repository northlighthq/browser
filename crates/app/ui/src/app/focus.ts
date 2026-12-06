// Requests from the browser to focus a field, shared by the sidebar, the top bar, the
// address bar and the find bar. Each request bumps a counter, which re-runs the effects
// that focus; a field mounted later does not take an old request as its own.

import { createSignal } from "solid-js";
import { send } from "./bridge";
import { ui } from "./store";

/** Bumped when the browser asks for the address bar (Ctrl+L). */
export const [focusAddress, setFocusAddress] = createSignal(0);
/** Whether the find bar is shown. */
export const [findOpen, setFindOpen] = createSignal(false);
/** Bumped when the browser asks for the find bar (Ctrl+F). */
export const [focusFind, setFocusFind] = createSignal(0);

/** Bumped when the browser asks for its lock card after the escape chord (Ctrl+Shift+L). */
export const [escapeRequest, setEscapeRequest] = createSignal(0);

/** Asks the address bar to take the focus. */
export const requestAddressFocus = () => setFocusAddress((n) => n + 1);

/** Bumped for F3 and Ctrl+G (`forward`) and with Shift (not), while the find bar is open. */
export const [findStep, setFindStep] = createSignal<{ forward: boolean } | null>(null);

/** Shows the find bar and asks it to take the focus. */
export function requestFind() {
  setFindOpen(true);
  setFocusFind((n) => n + 1);
}

/** Gives the shown page the keyboard focus (Escape from the sidebar's lists and bars). */
export function focusPage() {
  if (ui.active !== null) send({ cmd: "activate", id: ui.active, focus: true });
}
