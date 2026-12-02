// The real keyboard and mouse on the browser's own display (XTEST through xdotool).
// Native input goes to whichever view has the keyboard focus, as a user's does, where
// DevTools input goes straight to the page it is sent to; checks of where the focus is
// therefore need it.

import { execFileSync } from "node:child_process";
import { child, display, findProgram, ui } from "./harness.mjs";

const xdo = (...args) => execFileSync("xdotool", args.map(String), { env: { ...process.env, ...display.env } }).toString();

/**
 * Gives the browser's window the system's keyboard focus, as the window a user types in
 * has, and returns the real keyboard. Throws without the isolated display or xdotool:
 * the keys would go to the desktop.
 */
export const nativeKeyboard = () => {
  if (!display) throw new Error("needs the isolated display: keys would go to the desktop");
  if (!findProgram("xdotool")) throw new Error("needs xdotool to type on the isolated display");
  const [window] = xdo("search", "--onlyvisible", "--pid", child.pid).trim().split("\n");
  if (!window) throw new Error("no window of the browser on its display");
  xdo("windowfocus", "--sync", window);
  return { press: (key) => xdo("key", key), type: (text) => xdo("type", "--delay", 20, text) };
};

/**
 * Clicks the UI page at `at` (its own coordinates) with the real mouse. The window's
 * frame (its title bar) lies above the page: the outer height less the inner one.
 */
export const nativeClickUi = async (at) => {
  const [wx, wy, frame] = await ui.eval("[screenX, screenY, outerHeight - innerHeight]");
  xdo("mousemove", Math.round(wx + at.x), Math.round(wy + frame + at.y));
  xdo("click", 1);
};

/**
 * Clicks `at` (window coordinates, as the surface's `place` gives them) with the real
 * mouse. The browser's window is the only one on the isolated display, at its origin,
 * which the UI page reports as its screen position.
 */
export const nativeClickWindow = async (at) => {
  if (!display) throw new Error("needs the isolated display: the click would go to the desktop");
  if (!findProgram("xdotool")) throw new Error("needs xdotool to click on the isolated display");
  const [wx, wy] = await ui.eval("[screenX, screenY]");
  xdo("mousemove", Math.round(wx + at.x), Math.round(wy + at.y));
  xdo("click", 1);
};

/**
 * Presses the real mouse at `from` and releases it at `to` (window coordinates): a press
 * that is not a click on what it started on.
 */
export const nativePressAway = async (from, to) => {
  if (!display) throw new Error("needs the isolated display: the press would go to the desktop");
  if (!findProgram("xdotool")) throw new Error("needs xdotool to press on the isolated display");
  const [wx, wy] = await ui.eval("[screenX, screenY]");
  xdo("mousemove", Math.round(wx + from.x), Math.round(wy + from.y));
  xdo("mousedown", 1);
  xdo("mousemove", Math.round(wx + to.x), Math.round(wy + to.y));
  xdo("mouseup", 1);
};

/**
 * Presses a key on the real keyboard and returns the name of the document among
 * `sessions` ({ name: session }) it reached, or null when none did. The key is caught
 * before it does anything there.
 */
export const keyReaches = async (keyboard, sessions) => {
  const entries = Object.entries(sessions);
  for (const [, session] of entries) {
    await session.eval(`(() => { window.__keysSeen = 0;
      window.__keyTrap ??= (e) => { if (e.key === "q") { window.__keysSeen++; e.preventDefault(); e.stopImmediatePropagation(); } };
      addEventListener("keydown", window.__keyTrap, true); return true; })()`);
  }
  keyboard.press("q");
  let reached = null;
  for (let i = 0; i < 20 && reached === null; i++) {
    await new Promise((r) => setTimeout(r, 50));
    for (const [name, session] of entries) if (await session.eval("window.__keysSeen")) reached = name;
  }
  for (const [, session] of entries) await session.eval(`removeEventListener("keydown", window.__keyTrap, true), true`);
  return reached;
};
