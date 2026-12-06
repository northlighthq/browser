// The tab list's state: the tabs the sidebar lists (with a peeked workspace and the
// tabs a drag carries), the selection, where a drag would land and the landing of a drop
// that waits for the browser.
//
// Tabs are moved by dragging (see interact.ts). Ctrl+click adds a tab to the selection
// or takes it out, Shift+click selects the tabs shown from the last one clicked; the
// browser keeps the selection (`UiState::selection`), so menus and Ctrl+W act on it too.
// Dragging a selected tab takes them all; during a drag, Ctrl over other tabs picks them
// up. The stack lands in the order it was picked. A group is dragged by its header and
// moves with all its tabs. While tabs or a group are dragged over the list, rows slide
// apart where they would land.

import { createEffect, createMemo, createRoot, createSignal } from "solid-js";
import type { Group } from "../../bindings/Group";
import type { UiTab } from "../../bindings/UiTab";
import { send } from "../../app/bridge";
import { drag, onPickUp, type Payload } from "../../app/interact";
import { menuOpen } from "../../overlays/menu/state";
import { closeTab, ui } from "../../app/store";
import { captureRows } from "./glide";

/**
 * A workspace shown in the sidebar while tabs are dragged over its button, without
 * switching to it: switching swaps the page views, which ends the drag. Dropping in its
 * list then moves the tabs there and switches for real; ending the drag elsewhere goes
 * back to the workspace on screen.
 */
const [peek, setPeek] = createSignal<number | null>(null);
export const peekWorkspace = setPeek;
/** The workspace whose tabs the sidebar lists. */
export const viewedWorkspace = () => peek() ?? ui.activeWorkspace;

/**
 * A drop waiting for the browser to apply it. Until then the list keeps the layout of
 * the drag (dropped rows lifted, the gap open, a peeked workspace shown) instead of
 * springing back for the moment the commands take; then everything glides to the new
 * places, the dropped rows from where they were let go (`captureRows`).
 */
interface Landing {
  /** The dropped tabs, and the dropped group, if any. */
  tabs: number[];
  group: number | null;
  /** The drag image's top when dropped, in client coordinates; `null` outside the list. */
  top: number | null;
  /** Keys (`rowKey`) of the rows that made room when the drag was dropped. */
  shifted: Set<string>;
  /** Commands sent whose state pushes have not arrived yet. */
  pending: number;
}
export const [landing, setLanding] = createSignal<Landing | null>(null);
/** How long a drop waits for its commands before the list settles anyway, in ms. */
const LANDING_MS = 400;

/** Whether rows move under a drag or a landing; the active row then paints the highlight. */
export const rowsMoving = () => {
  const d = drag();
  return (!!d && d.payload.kind !== "workspace") || !!landing();
};

createRoot(() =>
  createEffect(() => {
    if (!drag() && !landing()) setPeek(null);
  }),
);

/** The tabs `payload` carries: the dragged tabs, or every tab of the dragged group. */
const carried = (payload: Payload) => {
  if (payload.kind === "tab") return payload.ids;
  if (payload.kind === "group") return ui.tabs.filter((t) => t.group === payload.id).map((t) => t.id);
  return [];
};

/**
 * Tabs of the workspace the sidebar lists, in list order (pinned first), plus the tabs
 * being dragged: they travel with the drag into a peeked workspace. Their rows (and a
 * dragged group's header) must also stay in the document, as Chromium ends a drag whose
 * source node is removed. Dropped tabs stay until their landing settles.
 */
export const shownTabs = () => {
  const d = drag();
  const travelling = d ? carried(d.payload) : (landing()?.tabs ?? []);
  return ui.tabs.filter((t) => t.workspace === viewedWorkspace() || travelling.includes(t.id));
};
export const pinnedTabs = () => shownTabs().filter((t) => t.pinned);
export const unpinnedTabs = () => shownTabs().filter((t) => !t.pinned);
export const groupById = (id: number | null) => (id === null ? undefined : ui.groups.find((g) => g.id === id));
export const tabById = (id: number) => ui.tabs.find((t) => t.id === id);
export const membersOf = (group: number) => unpinnedTabs().filter((t) => t.group === group);

// ------------------------------------------------------------------ selection

/** The selected tabs, in the order they were picked (none, or two or more). */
export const selected = () => ui.selection;
export const clearSelection = () => {
  if (ui.selection.length > 0) send({ cmd: "clear_selection" });
};

// Escape, a press anywhere but on a tab (or in a menu) and the focus leaving for a page
// end the selection; the focus moving into a menu opened on it does not.
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !menuOpen()) clearSelection();
});
document.addEventListener("pointerdown", (e) => {
  if (!(e.target as Element).closest(".tab, .tile, .menu")) clearSelection();
});
window.addEventListener("blur", () => {
  if (!menuOpen() && !drag()) clearSelection();
});

/** The tabs a drag that starts on `id` takes: the selection if `id` is in it. */
function dragged(id: number): Payload {
  const s = selected();
  return { kind: "tab", ids: s.includes(id) ? [...s] : [id] };
}

/**
 * Web addresses of the tabs a drag carries, handed to other applications. Only tabs of
 * the default session: what a drag carries reaches whatever it is dropped on, another
 * window's page included, and a private or container tab's address would leave its
 * session there.
 */
const urlsOf = (p: Payload) =>
  carried(p)
    .map((t) => tabById(t))
    .filter((t) => t?.session.kind === "default")
    .map((t) => t?.url ?? "")
    .filter((u) => /^(https?|file):/.test(u));

/** The rows (and tiles) of the tabs a drag carries. */
const carriedRows = (p: Payload) =>
  carried(p)
    .map((t) => document.querySelector<HTMLElement>(`[data-id="${t}"]`))
    .filter((x): x is HTMLElement => !!x);

export const tabSource = (id: number) => ({
  payload: () => dragged(id),
  urls: urlsOf,
  extra: (p: Payload) => (p.kind === "tab" ? p.ids.length - 1 : 0),
  lifted: carriedRows,
});

/** A group dragged by its header takes its header and all its tabs; the image counts them. */
export const groupSource = (id: number) => ({
  payload: (): Payload => ({ kind: "group", id }),
  urls: urlsOf,
  extra: (p: Payload) => carried(p).length,
  lifted: (p: Payload) => [...document.querySelectorAll<HTMLElement>(`.tabs > [data-group="${id}"]`), ...carriedRows(p)],
});

// Ctrl over a tab during a drag picks it up (see interact.ts).
onPickUp({
  find: (el) => {
    const id = Number(el.closest<HTMLElement>(".tab, .tile")?.dataset.id);
    return Number.isFinite(id) && id > 0 ? id : null;
  },
  element: (id) => document.querySelector<HTMLElement>(`.tab[data-id="${id}"], .tile[data-id="${id}"]`),
});

// ------------------------------------------------------------------ rows and slots

/** A row of the list: a tab, or a group's header. */
export type Item = UiTab | Group;
export const isGroup = (item: Item): item is Group => "collapsed" in item;
/** The key of an item's row, as `rowKey` reads it from the element. */
const itemKey = (item: Item) => (isGroup(item) ? `g${item.id}` : `t${item.id}`);

/**
 * The rows in order: ungrouped tabs, and each group's header followed by its tabs (only
 * the active one while the group is collapsed). Store objects keep their identity across
 * pushes, so `<For>` keeps the DOM nodes.
 */
export const items = createRoot(() =>
  createMemo<Item[]>(() => {
    const out: Item[] = [];
    let previous: number | null = null;
    for (const tab of unpinnedTabs()) {
      const group = groupById(tab.group);
      if (group && tab.group !== previous) out.push(group);
      previous = tab.group;
      if (!group?.collapsed || tab.id === ui.active) out.push(tab);
    }
    return out;
  }),
);

/** Where dragged tabs would land: before tab `before` (`null`: the end), in `group`;
 * `index` is the row they would take, used to make room. */
interface Slot {
  index: number;
  before: number | null;
  group: number | null;
}
export const [slot, setSlot] = createSignal<Slot | null>(null);
createRoot(() =>
  createEffect(() => {
    if (!drag()) setSlot(null);
  }),
);

/** The unpinned tab after `id` in list order (hidden ones in collapsed groups count). */
function nextTab(id: number): number | null {
  const tabs = unpinnedTabs();
  const index = tabs.findIndex((t) => t.id === id);
  return tabs[index + 1]?.id ?? null;
}

/**
 * The landing place for what `payload` carries with the pointer at height `clientY`.
 *
 * It is found from where the rows are in the layout (`offsetTop`, which ignores
 * transforms), not from the element under the pointer: rows slide to make room, and a
 * row sliding away from the pointer would change the place, slide back and so on, so
 * the rows would flicker. The lifted rows (folded to no height) are skipped.
 *
 * A group lands only between blocks, so another group counts as one block: the pointer
 * in its upper half lands before it, in its lower half after it.
 *
 * Tabs land in a group over the lower half of its header (first) or over one of its
 * tabs, the lower half of its last shown tab included (last); the gap below the group
 * leads to the row after it, outside the group.
 */
export function slotFromY(clientY: number, payload: Payload): Slot {
  const end: Slot = { index: items().length, before: null, group: null };
  const list = document.querySelector<HTMLElement>(".list");
  const container = list?.querySelector<HTMLElement>(".tabs");
  if (!list || !container) return end;
  const rows = items();
  const els = [...container.children].filter((el): el is HTMLElement => el.classList.contains("row"));
  if (els.length !== rows.length) return end;
  // The pointer in the list's content coordinates, the ones `offsetTop` uses.
  const y = clientY - list.getBoundingClientRect().top + list.scrollTop;
  for (let k = 0; k < rows.length; k++) {
    const item = rows[k];
    const el = els[k];
    if (!item || !el || el.classList.contains("drag-source")) continue;
    const top = el.offsetTop;
    const mid = top + el.offsetHeight / 2;
    if (payload.kind === "group") {
      let last = k;
      while (isGroup(item) && last + 1 < rows.length && (rows[last + 1] as UiTab).group === item.id) last++;
      const bottom = (els[last]?.offsetTop ?? top) + (els[last]?.offsetHeight ?? 0);
      const before = isGroup(item) ? (membersOf(item.id)[0]?.id ?? null) : item.id;
      if (y < (top + bottom) / 2) return { index: k, before, group: null };
      k = last;
      continue;
    }
    if (isGroup(item)) {
      const first = membersOf(item.id)[0]?.id ?? null;
      // Upper half of a header: just above the group. Lower half: its first tab.
      if (y < mid) return { index: k, before: first, group: null };
      if (y < top + el.offsetHeight) return { index: k + 1, before: first, group: item.id };
      continue;
    }
    if (y < mid) return { index: k, before: item.id, group: item.group };
    if (item.group !== null && y < top + el.offsetHeight) {
      let next = k + 1;
      while (next < rows.length && els[next]?.classList.contains("drag-source")) next++;
      const after = rows[next];
      const last = after === undefined || isGroup(after) || after.group !== item.group;
      if (!last) continue;
      // The tabs carried cannot be their own landmark.
      const moving = carried(payload);
      let before = nextTab(item.id);
      while (before !== null && moving.includes(before)) before = nextTab(before);
      return { index: next, before, group: item.group };
    }
  }
  return end;
}

/**
 * Moves tabs `ids`, in order, to `place` in `workspace` (by default the one listed);
 * the browser unpins them and keeps them out of a group they may not join
 * (`Command::MoveTabs`). A drop in a peeked workspace then switches to it. Returns how
 * many commands were sent.
 */
export function moveTabs(ids: number[], place: { before: number | null; group: number | null }, workspace = viewedWorkspace()) {
  send({ cmd: "move_tabs", ids, before: place.before, workspace, group: place.group });
  return 1 + switchAfterPeek(workspace);
}

/**
 * Moves group `id` with all its tabs to just before tab `before` (`null`: the end) in
 * `workspace` (by default the one listed). A drop in a peeked workspace then switches
 * to it. Returns how many commands were sent.
 */
export function moveGroup(id: number, before: number | null, workspace = viewedWorkspace()) {
  // The group cannot be its own landmark: land before the first tab after it.
  while (before !== null && tabById(before)?.group === id) before = nextTab(before);
  send({ cmd: "move_group", id, before, workspace });
  return 1 + switchAfterPeek(workspace);
}

/** After a drop in the peeked `workspace`, switches to it; returns the commands sent. */
function switchAfterPeek(workspace: number) {
  if (peek() !== workspace || workspace === ui.activeWorkspace) return 0;
  send({ cmd: "switch_workspace", id: workspace, focus: true });
  return 1;
}

/**
 * Holds the list in the layout of the drag that is being dropped until the browser has
 * answered the `sent` commands (see `Landing`); `top` is where the drag image was let
 * go, in client coordinates, or `null` for a drop outside the list. Call it from a drop
 * handler, while the drag is still current.
 */
export function land(payload: Payload, top: number | null, sent: number) {
  if (sent === 0 || payload.kind === "workspace") return;
  const shifted = new Set(items().filter((item) => shiftOf(item) === "down").map(itemKey));
  const l: Landing = { tabs: carried(payload), group: payload.kind === "group" ? payload.id : null, top, shifted, pending: sent };
  setLanding(l);
  setTimeout(() => landing() === l && captureRows(false)(), LANDING_MS);
}
// A drag that starts while a drop still lands takes over the list's layout.
createRoot(() =>
  createEffect(() => {
    if (drag()) setLanding(null);
  }),
);

/** Whether tab `id` was dropped and waits for its landing (its row stays lifted). */
export const isLanding = (id: number) => !!landing()?.tabs.includes(id);

/** Whether the row `item` is lifted out of the list by a drag carrying `payload`. */
function liftedBy(payload: Payload, item: Item): boolean {
  if (payload.kind === "tab") return !isGroup(item) && payload.ids.includes(item.id);
  if (payload.kind === "group") return isGroup(item) ? item.id === payload.id : item.group === payload.id;
  return false;
}

/**
 * Whether the row `item` slides down to open the gap where the dragged tabs or group
 * would land. The dragged rows themselves fold away while they are lifted (styles/drag.css),
 * so the gap is the only space they take. While a drop lands, the gap stays as it was.
 */
export function shiftOf(item: Item): "up" | "down" | null {
  const d = drag();
  if (!d) return landing()?.shifted.has(itemKey(item)) ? "down" : null;
  const s = slot();
  if (d.payload.kind === "workspace" || !s) return null;
  const k = items().indexOf(item);
  if (k < 0 || liftedBy(d.payload, item)) return null;
  return k >= s.index ? "down" : null;
}

/** Drops a drag carrying tabs or a group at height `y` of the list. */
export function dropInList(p: Payload, y: number) {
  const place = slotFromY(y, p);
  const grab = drag()?.grab.y;
  const sent = p.kind === "tab" ? moveTabs(p.ids, place) : p.kind === "group" ? moveGroup(p.id, place.before) : 0;
  land(p, grab === undefined ? null : y - grab, sent);
}

export const acceptsTabs = (p: Payload) => p.kind === "tab";
export const acceptsRows = (p: Payload) => p.kind === "tab" || p.kind === "group";
export const unpinnedIn = (p: Payload) => (p.kind === "tab" ? p.ids.filter((id) => !tabById(id)?.pinned) : []);

/**
 * A press on a tab shows it at once without moving the keyboard focus (which would
 * release the press, see `Command::Activate`); a click gives the page the focus and
 * ends the selection. Ctrl+click and Shift+click select instead (see
 * `tabs::Selection`), middle-click closes.
 */
export const tabPointer = (id: number) => ({
  onPointerDown: (e: PointerEvent) => {
    if (e.button === 0 && !e.ctrlKey && !e.shiftKey) send({ cmd: "activate", id, focus: false });
  },
  onClick: (e: MouseEvent) => {
    if (e.shiftKey) return send({ cmd: "select_tab", id, mode: "range" });
    if (e.ctrlKey) return send({ cmd: "select_tab", id, mode: "toggle" });
    clearSelection();
    send({ cmd: "activate", id, focus: true });
  },
  onMouseDown: (e: MouseEvent) => {
    if (e.button === 1) closeTab(id);
  },
});
