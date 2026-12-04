// Input the checks send through DevTools: mouse presses and clicks, keys, native tab
// drags, and a fixture page to send input to.

import { origin } from "./fixtures.mjs";
import { sleep, targets, waitFor, Session, ui, command, atRest, activeTitle } from "./harness.mjs";

/** The centre of the first element matching `selector` in a session's page, scrolled into view. */
export const centerOf = async (session, selector) => {
  await atRest(session);
  return session.call((selector) => {
    const e = document.querySelector(selector);
    if (!e) return null; e.scrollIntoView({ block: "nearest" });
    const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, selector);
};

export const rightClick = async (session, at) => {
  if (!at) throw new Error("nothing to right-click");
  for (const type of ["mousePressed", "mouseReleased"]) {
    await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "right", buttons: type === "mousePressed" ? 2 : 0, clickCount: 1 });
  }
};

const KEY_CODES = { Escape: 27, ArrowDown: 40, ArrowRight: 39, t: 84 };

export const press = async (session, key) => {
  for (const type of ["keyDown", "keyUp"]) {
    await session.send("Input.dispatchKeyEvent", { type, key, code: key.length === 1 ? `Key${key.toUpperCase()}` : key, windowsVirtualKeyCode: KEY_CODES[key] });
  }
};

export const mouse = (type, x, y) => ui.send("Input.dispatchMouseEvent",
  { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });

// Tab drags are native (HTML drag and drop). DevTools intercepts the drag the press
// starts and replays it as drag events, so no system drag session is needed.
// A point may carry `rest` (ms) to stay there, for actions that run on resting, or be
// a function that finds it when the drag gets there (after such an action).
export const nativeDrag = async (from, to, { via = [] } = {}) => {
  await ui.send("Input.setInterceptDrags", { enabled: true });
  const intercepted = ui.once("Input.dragIntercepted", 3000);
  await mouse("mousePressed", from.x, from.y);
  for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
  const { data } = await intercepted;
  const dragEvent = (type, p) => ui.send("Input.dispatchDragEvent", { type, x: p.x, y: p.y, data });
  await dragEvent("dragEnter", from);
  let last = from;
  for (const step of [...via, to]) {
    last = typeof step === "function" ? await step() : step;
    await dragEvent("dragOver", last);
    if (last.rest) await sleep(last.rest);
  }
  await dragEvent("dragOver", last);
  await dragEvent("drop", last);
  await mouse("mouseReleased", last.x, last.y);
  await ui.send("Input.setInterceptDrags", { enabled: false });
};

/** A left click with modifier keys held (DevTools modifiers: Alt 1, Ctrl 2, Shift 8). */
export const modifiedClick = async (session, at, modifiers) => {
  if (!at) throw new Error("nothing to click");
  for (const type of ["mousePressed", "mouseReleased"]) {
    await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1, modifiers });
  }
};

export const leftClick = async (session, at) => {
  if (!at) throw new Error("nothing to click");
  for (const type of ["mousePressed", "mouseReleased"]) {
    await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
  }
};

// A native drag held step by step, to look at the list between events. `over` may hold
// modifier keys (DevTools modifiers: Ctrl 2, Shift 8).
export const heldDrag = async (from) => {
  await ui.send("Input.setInterceptDrags", { enabled: true });
  const intercepted = ui.once("Input.dragIntercepted");
  await mouse("mousePressed", from.x, from.y);
  for (let i = 1; i <= 4; i++) await mouse("mouseMoved", from.x, from.y + i * 3);
  const { data } = await Promise.race([intercepted, sleep(3000).then(() => { throw new Error("no drag started"); })]);
  const event = (type, p, modifiers = 0) => ui.send("Input.dispatchDragEvent", { type, x: p.x, y: p.y, data, modifiers });
  await event("dragEnter", from);
  const end = async (type, p) => {
    await event(type, p);
    await mouse("mouseReleased", p.x, p.y);
    await ui.send("Input.setInterceptDrags", { enabled: false });
  };
  return { over: (p, modifiers) => event("dragOver", p, modifiers), drop: (p) => end("drop", p), cancel: (p) => end("dragCancel", p) };
};

// The active tab, showing a fixture page, for checks that send input to a page.
export const fixturePage = async () => {
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
  const target = await waitFor("its target", async () => (await targets()).find((t) => t.url.startsWith(origin)));
  return new Session(target.webSocketDebuggerUrl);
};

export const click = async (target, p, button, clickCount = 1) => {
  await target.send("Input.dispatchMouseEvent", { type: "mousePressed", x: p.x, y: p.y, button, clickCount, buttons: button === "middle" ? 4 : 1 });
  await target.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: p.x, y: p.y, button, clickCount, buttons: 0 });
};
