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
// hovering another tab with Shift held adds it to the drag, in that order. The data
// handed to other applications is fixed when the drag starts, so tabs added on the way
// move with it inside the browser but are not part of what another application gets.
//
// Targets are found from `dragover` events, which the system sends whether or not the
// window paints frames, so a drag lands where the pointer is even when the window is
// hidden. Positions are set through CSSOM properties, which the page's
// Content-Security-Policy allows (inline style attributes are not).

import { createSignal } from "solid-js";

export type Payload = { kind: "tab"; ids: number[] } | { kind: "group"; id: number } | { kind: "workspace"; id: number };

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
  /** The element of the target under the pointer, if it accepts the payload. */
  over: HTMLElement | null;
  /** Where the pointer holds the drag image, from its top left corner. */
  grab: { x: number; y: number };
}

/** Media type of the browser's own tab drags, for drops between its windows. */
export const TAB_MIME = "application/x-northlight-tabs";
/** Media types of the browser's own drags, by payload kind. */
const MIME: Record<Payload["kind"], string> = {
  tab: TAB_MIME,
  group: "application/x-northlight-group",
  workspace: "application/x-northlight-workspace",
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
let shiftWasDown = false;
let sources: HTMLElement[] = [];

/** Hook asked, on Shift over an element during a tab drag, for a tab to add. */
let addOnShift: ((el: Element) => number | null) | null = null;

/** Lets the tab list name the tab under the pointer for Shift-to-add. */
export function onShiftAdd(find: (el: Element) => number | null) {
  addOnShift = find;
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

function finish() {
  clearTimeout(dwellTimer);
  over?.[0].classList.remove("drag-over");
  over = null;
  for (const el of sources) el.classList.remove("drag-source");
  sources = [];
  document.querySelectorAll(".drag-source").forEach((el) => el.classList.remove("drag-source"));
  document.body.classList.remove("dragging");
  delete document.body.dataset.drag;
  setCurrent(null);
}

// Both events are handled the same way: HTML drag and drop only treats an element as a
// drop target when `dragenter` is cancelled too, and a drag that enters an element and
// stays still may get no `dragover` before the dwell is due.
function onDragOver(e: DragEvent) {
  const d = current();
  if (!d) return;
  // Shift pressed over another tab adds it to the drag.
  if (e.shiftKey && !shiftWasDown && d.payload.kind === "tab" && addOnShift) {
    const id = addOnShift(e.target as Element);
    if (id !== null && !d.payload.ids.includes(id)) {
      const payload: Payload = { kind: "tab", ids: [...d.payload.ids, id] };
      setCurrent({ ...d, payload });
      const row = document.querySelector<HTMLElement>(`[data-id="${id}"]`);
      if (row) {
        row.classList.add("drag-source");
        sources.push(row);
      }
    }
  }
  shiftWasDown = e.shiftKey;
  const payload = current()?.payload ?? d.payload;
  const found = targetFrom(e.target as Element, payload);
  enter(found, payload);
  if (found) {
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
    found[1].over?.(payload, e.clientX, e.clientY, found[0]);
  }
  if (current()?.over !== (over?.[0] ?? null)) setCurrent({ ...d, payload, over: over?.[0] ?? null });
}
document.addEventListener("dragenter", onDragOver);
document.addEventListener("dragover", onDragOver);

document.addEventListener("drop", (e) => {
  const d = current();
  if (!d) return;
  e.preventDefault();
  const found = targetFrom(e.target as Element, d.payload);
  if (found) found[1].drop(d.payload, e.clientX, e.clientY, found[0]);
  finish();
});

document.addEventListener("dragend", () => finish());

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
    shiftWasDown = e.shiftKey;
    sources = source.lifted?.(payload) ?? [el];
    for (const s of sources) s.classList.add("drag-source");
    document.body.classList.add("dragging");
    // What is dragged, for styles that differ by kind (`body[data-drag="tab"]`).
    document.body.dataset.drag = payload.kind;
    setCurrent({ payload, over: null, grab: { x: e.clientX - rect.left, y: e.clientY - rect.top } });
  });
}
