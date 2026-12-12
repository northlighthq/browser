// Drag and drop for the sidebar, on the system's native drag and drop.
//
// Drags are native (HTML drag and drop) so that the dragged image is drawn by the
// system: it shows over the page and outside the window, and dropping tabs on a text
// field or another application gives it their URLs. Inside the sidebar, targets are
// declared by elements and told when a drag enters, moves over, rests on (dwell) and
// leaves them, and when it is dropped; that is how rows make room, workspaces open and
// groups expand under a dragged tab.
//
// While dragging, the system delivers no clicks, but it reports the modifier keys:
// moving over other tabs with Ctrl (or Shift) held picks them up, in that order. The
// data handed to other applications and the system's drag image are fixed when the drag
// starts, so tabs picked up on the way move with it inside the browser but are not part
// of what another application gets; the page shows how many the drag carries below the
// image. Other mouse buttons cannot pick tabs up: on X11 the system's drag loop drops
// at the release of any button and reports the buttons only with pointer movements.
//
// Targets are found from `dragover` events, which the system sends whether or not the
// window paints frames, so a drag lands where the pointer is even when the window is
// hidden. Positions are set through CSSOM properties, which the page's
// Content-Security-Policy allows (inline style attributes are not).
//
// Tabs move between windows too. The page that starts a tab drag tells the browser
// which tabs it carries, and the browser tells the other windows' pages; a drag that
// enters this page with the browser's tab media type is taken as that drag. The ids are
// never read from the drag's data, which a web page could forge: the browser moves only
// the tabs of the drag it was told about. Tabs let go outside every window move to a
// new window there.

import { createSignal } from "solid-js";
import type { BookmarkNode } from "../bindings/BookmarkNode";
import { send } from "./bridge";
import { ui } from "./store";
import { MOTION } from "./motion";

export type Payload =
  | { kind: "tab"; ids: number[] }
  | { kind: "group"; id: number }
  | { kind: "workspace"; id: number }
  | { kind: "bookmarks"; nodes: BookmarkNode[] };

export interface Target {
  accepts(payload: Payload): boolean;
  /** Every pointer move over the target, for previews of where the drop would land. */
  over?(payload: Payload, x: number, y: number, el: HTMLElement): void;
  leave?(payload: Payload): void;
  /** Runs once when the drag has rested on the target for `ms` without leaving it. */
  dwell?: { ms: number; run(payload: Payload): void };
  drop(payload: Payload, x: number, y: number, el: HTMLElement): void;
}

export interface Drag {
  payload: Payload;
  /** How many tabs the drag carried when it started (shown on the system's image). */
  started: number;
  /** The element of the target under the pointer, if it accepts the payload. */
  over: HTMLElement | null;
  /** Where the pointer holds the drag image, from its top left corner, and its height. */
  grab: { x: number; y: number; h: number };
  /** Started by another window's page: tabs of that window (see `onForeignDrag`). */
  foreign?: boolean;
}

/** Media type of the browser's own tab drags, for drops between its windows. */
export const TAB_MIME = "application/x-nyzuri-tabs";
/** Media types of the browser's own drags, by payload kind. */
const MIME: Record<Payload["kind"], string> = {
  tab: TAB_MIME,
  group: "application/x-nyzuri-group",
  workspace: "application/x-nyzuri-workspace",
  bookmarks: "application/x-nyzuri-bookmarks",
};

const [current, setCurrent] = createSignal<Drag | null>(null);
/** The drag in progress inside this window, or `null`. */
export const drag = current;

const targets = new WeakMap<Element, Target>();

/** Declares `el` a drop target. Use as `ref={(el) => target(el, {...})}`. */
export function target(el: HTMLElement, t: Target) {
  targets.set(el, t);
}

function targetFrom(start: Element | null, payload: Payload): [HTMLElement, Target] | null {
  for (let el = start; el; el = el.parentElement) {
    const t = targets.get(el);
    if (t?.accepts(payload)) return [el as HTMLElement, t];
  }
  return null;
}

let over: [HTMLElement, Target] | null = null;
let dwellTimer = 0;
let sources: HTMLElement[] = [];

/** How the tab list takes part in picking up tabs during a drag. */
export interface PickUp {
  /** The tab whose row or tile holds `el`, if any. */
  find(el: Element): number | null;
  /** The element that stands for tab `id` (its row or tile). */
  element(id: number): HTMLElement | null;
}
let pickUp: PickUp | null = null;

/** Lets the tab list name the tabs under the pointer to pick up during a drag. */
export function onPickUp(p: PickUp) {
  pickUp = p;
}

/**
 * How the last drag ended: dropped on a target of this page, let go outside the
 * browser's window (nothing in the window handles that yet), or anywhere else.
 */
export type DragEnd = "dropped" | "outside" | "cancelled";
const [ended, setEnded] = createSignal<DragEnd | null>(null);
export const lastDragEnd = ended;

const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

/**
 * Adds tab `id` to a tab drag: its row joins the lifted ones, and a copy of it flies
 * from where it was to the pointer at `x`, `y`, shrinking into the stack.
 */
function pick(d: Drag, id: number, x: number, y: number) {
  if (d.foreign || d.payload.kind !== "tab" || d.payload.ids.includes(id)) return;
  const ids = [...d.payload.ids, id];
  setCurrent({ ...d, payload: { kind: "tab", ids } });
  send({ cmd: "start_tab_drag", ids });
  const el = pickUp?.element(id);
  if (!el) return;
  if (!reducedMotion.matches) {
    const r = el.getBoundingClientRect();
    const ghost = el.cloneNode(true) as HTMLElement;
    ghost.classList.add("pick-ghost");
    ghost.classList.remove("active", "selected", "shift-down", "shift-up", "drag-over");
    ghost.style.setProperty("--x", `${r.left}px`);
    ghost.style.setProperty("--y", `${r.top}px`);
    ghost.style.setProperty("--w", `${r.width}px`);
    ghost.style.setProperty("--h", `${r.height}px`);
    document.body.append(ghost);
    const dx = x - (r.left + r.width / 2);
    const dy = y - (r.top + r.height / 2);
    ghost.animate(
      [
        { transform: "translate(0, 0) scale(1)", opacity: 1 },
        { transform: `translate(${dx}px, ${dy}px) scale(0.55)`, opacity: 0 },
      ],
      { duration: MOTION.enter, easing: "cubic-bezier(0.55, 0, 0.75, 0.4)", fill: "forwards" },
    ).onfinish = () => ghost.remove();
  }
  el.classList.add("drag-source");
  sources.push(el);
}

function enter(found: [HTMLElement, Target] | null, payload: Payload) {
  if (found?.[0] === over?.[0]) return;
  if (over) {
    over[0].classList.remove("drag-over");
    over[1].leave?.(payload);
  }
  clearTimeout(dwellTimer);
  over = found;
  if (over) {
    over[0].classList.add("drag-over");
    const dwell = over[1].dwell;
    const el = over[0];
    if (dwell) {
      dwellTimer = window.setTimeout(() => {
        const d = current();
        if (d && over?.[0] === el) dwell.run(d.payload);
      }, dwell.ms);
    }
  }
}

/**
 * Ends the drag. A tab drag this page started tells the browser, with the point on the
 * screen where it was let go outside the window, if it was.
 */
function finish(end: DragEnd, screen: [number, number] | null = null) {
  const d = current();
  if (d && !d.foreign && d.payload.kind === "tab") send({ cmd: "end_tab_drag", screen });
  foreignDepth = 0;
  setEnded(end);
  clearTimeout(dwellTimer);
  over?.[0].classList.remove("drag-over");
  over = null;
  for (const el of sources) el.classList.remove("drag-source");
  sources = [];
  document.querySelectorAll(".drag-source").forEach((el) => el.classList.remove("drag-source"));
  document.body.classList.remove("dragging");
  delete document.body.dataset.drag;
  count?.remove();
  count = null;
  setCurrent(null);
}

// Both events are handled the same way: HTML drag and drop only treats an element as a
// drop target when `dragenter` is cancelled too, and a drag that enters an element and
// stays still may get no `dragover` before the dwell is due.
function onDragOver(e: DragEvent) {
  let d = current();
  // Tabs of another window, dragged in.
  if (!d && foreign && e.dataTransfer?.types.includes(TAB_MIME)) {
    d = { payload: { kind: "tab", ids: foreign }, started: foreign.length, over: null, grab: FOREIGN_GRAB, foreign: true };
    setCurrent(d);
    document.body.classList.add("dragging");
    document.body.dataset.drag = "tab";
  }
  if (!d) return;
  // Ctrl or Shift held over another tab picks it up.
  if ((e.ctrlKey || e.shiftKey) && pickUp) {
    const id = pickUp.find(e.target as Element);
    if (id !== null) pick(d, id, e.clientX, e.clientY);
  }
  const payload = current()?.payload ?? d.payload;
  const found = targetFrom(e.target as Element, payload);
  enter(found, payload);
  if (found) {
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
    found[1].over?.(payload, e.clientX, e.clientY, found[0]);
  }
  if (current()?.over !== (over?.[0] ?? null)) setCurrent({ ...d, payload, over: over?.[0] ?? null });
  showCount(payload, d, e.clientX, e.clientY);
}

/**
 * Below the system's drag image, how many tabs the drag carries once it picked up more
 * than it started with: the image itself cannot change during the drag.
 */
let count: HTMLElement | null = null;
function showCount(payload: Payload, d: Drag, x: number, y: number) {
  const n = payload.kind === "tab" ? payload.ids.length : 0;
  if (n <= d.started) return;
  if (!count) {
    count = document.createElement("div");
    count.className = "drag-pile";
    document.body.append(count);
  }
  const text = `${n} tabs`;
  if (count.textContent !== text) {
    count.textContent = text;
    if (!reducedMotion.matches) {
      count.animate([{ transform: "scale(1.25)" }, { transform: "scale(1)" }], { duration: MOTION.enter, easing: "cubic-bezier(0.22, 1.18, 0.36, 1)" });
    }
  }
  count.style.setProperty("--x", `${x - d.grab.x + 10}px`);
  count.style.setProperty("--y", `${y - d.grab.y + d.grab.h + 6}px`);
}
document.addEventListener("dragenter", onDragOver);
document.addEventListener("dragover", onDragOver);

/** The tabs another window's page is dragging, as the browser told this page. */
let foreign: number[] | null = null;
/** Where the pointer holds a drag from another window: its image is that page's. */
const FOREIGN_GRAB = { x: 24, y: 16, h: 32 };
/** How many elements of this page a drag from another window is inside of. */
let foreignDepth = 0;

/** The browser's word on the tab drag of another window: its tabs, or `null` once it ended. */
export function onForeignDrag(ids: number[] | null) {
  foreign = ids;
  // A drop here is reported by this page's own `drop`, which may come a little after
  // the other page reported the end.
  if (!ids && current()?.foreign) setTimeout(() => current()?.foreign && !foreign && finish("cancelled"), 300);
}

// A drag from another window that leaves the page ends here: no `dragend` comes to a
// page that did not start the drag.
document.addEventListener("dragenter", () => {
  if (current()?.foreign) foreignDepth++;
});
document.addEventListener("dragleave", () => {
  if (current()?.foreign && --foreignDepth <= 0) finish("cancelled");
});

document.addEventListener("drop", (e) => {
  const d = current();
  if (!d) return;
  e.preventDefault();
  const found = targetFrom(e.target as Element, d.payload);
  if (found) found[1].drop(d.payload, e.clientX, e.clientY, found[0]);
  finish(found ? "dropped" : "cancelled");
});

document.addEventListener("dragend", (e) => {
  // A drop on this page has finished the drag already.
  if (!current()) return;
  // Let go outside the window: past its edges on the screen.
  const outside = e.screenX < screenX || e.screenY < screenY || e.screenX >= screenX + outerWidth || e.screenY >= screenY + outerHeight;
  // Tabs let go outside go to a new window there, unless they are all of this window's
  // tabs or another window's sidebar takes them (the browser waits a moment for that
  // drop). `dropEffect` cannot tell a drop on nothing from one another window or
  // application took: on X11 Chromium reports the last operation a target offered,
  // even after the pointer left every target. Tabs dropped on another application
  // therefore give it their URLs and also move to a new window.
  const d = current();
  const torn = outside && d?.payload.kind === "tab" && d.payload.ids.length < ui.tabs.length;
  finish(outside ? "outside" : "cancelled", torn ? [e.screenX, e.screenY] : null);
});

export interface DragSource {
  payload(): Payload;
  /** Text and URLs handed to whatever the drag is dropped on outside the sidebar. */
  urls?(payload: Payload): string[];
  /** How many items the drag carries beyond the one grabbed (shown as "+N"). */
  extra?(payload: Payload): number;
  /** The elements the drag takes along (marked `drag-source`); by default the grabbed one. */
  lifted?(payload: Payload): HTMLElement[];
}

/**
 * Makes `el` start native drags. Use as `ref={(el) => draggable(el, {...})}` together
 * with `draggable="true"` on the element.
 */
export function draggable(el: HTMLElement, source: DragSource) {
  el.addEventListener("dragstart", (e) => {
    const payload = source.payload();
    const dt = e.dataTransfer;
    if (!dt) return;
    const urls = source.urls?.(payload) ?? [];
    if (urls.length) {
      dt.setData("text/uri-list", urls.join("\r\n"));
      dt.setData("text/plain", urls.join("\n"));
    }
    dt.setData(MIME[payload.kind], JSON.stringify(payload));
    dt.effectAllowed = "copyMove";
    // The drag image is a copy of the grabbed element itself, held where it was grabbed,
    // so what moves under the pointer is the tab (or workspace), not a label. Several
    // tabs show as a stack with a count. The active tab keeps its `active` class, so its
    // image carries the selection highlight (styles/drag.css); the Shift selection is not shown.
    const rect = el.getBoundingClientRect();
    const image = el.cloneNode(true) as HTMLElement;
    image.classList.add("drag-image");
    image.classList.remove("drag-source", "shift-up", "shift-down", "drag-over", "selected");
    image.style.setProperty("--w", `${rect.width}px`);
    image.style.setProperty("--h", `${rect.height}px`);
    const extra = source.extra?.(payload) ?? 0;
    if (extra > 0) {
      image.classList.add("stacked");
      const badge = document.createElement("span");
      badge.className = "drag-count";
      badge.textContent = `+${extra}`;
      image.append(badge);
    }
    document.body.append(image);
    dt.setDragImage(image, e.clientX - rect.left, e.clientY - rect.top);
    setTimeout(() => image.remove(), 0);
    sources = source.lifted?.(payload) ?? [el];
    for (const s of sources) s.classList.add("drag-source");
    document.body.classList.add("dragging");
    // What is dragged, for styles that differ by kind (`body[data-drag="tab"]`).
    document.body.dataset.drag = payload.kind;
    const started = payload.kind === "tab" ? payload.ids.length : 0;
    if (payload.kind === "tab") send({ cmd: "start_tab_drag", ids: payload.ids });
    setCurrent({ payload, started, over: null, grab: { x: e.clientX - rect.left, y: e.clientY - rect.top, h: rect.height } });
  });
}
