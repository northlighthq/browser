// The tab list: pinned tiles, then the tabs of the workspace on screen, with each group
// shown as a header followed by its tabs.
//
// Tabs are moved by dragging (see interact.ts). Shift+click selects several tabs, in
// order, and dragging one of them takes them all; during a drag, Shift over another tab
// adds it. A group is dragged by its header and moves with all its tabs. While tabs or a
// group are dragged over the list, rows slide apart where they would land.

import { onPerform } from "./menu";
import { createEffect, createMemo, createSignal, For, Match, Show, Switch } from "solid-js";
import { shownAddress } from "./address";
import type { Container } from "./bindings/Container";
import type { Group } from "./bindings/Group";
import type { UiTab } from "./bindings/UiTab";
import { send } from "./bridge";
import { BoxIcon, ChevronDownIcon, CloseIcon, FolderIcon, FolderOpenIcon, GlobeIcon, IncognitoIcon, MutedIcon, PinIcon, PlusIcon, SpeakerIcon } from "./icons";
import { drag, draggable, onShiftAdd, type Payload, target } from "./interact";
import { closeTab, closing, FAVICON_PREFIX, ui } from "./store";

/** How long dragged tabs rest on a collapsed group before it opens, in ms. */
const EXPAND_DWELL_MS = 550;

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
const [landing, setLanding] = createSignal<Landing | null>(null);
/** How long a drop waits for its commands before the list settles anyway, in ms. */
const LANDING_MS = 400;

/** Whether rows move under a drag or a landing; the active row then paints the highlight. */
export const rowsMoving = () => {
  const d = drag();
  return (!!d && d.payload.kind !== "workspace") || !!landing();
};

createEffect(() => {
  if (!drag() && !landing()) setPeek(null);
});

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
const unpinnedTabs = () => shownTabs().filter((t) => !t.pinned);
const groupById = (id: number | null) => (id === null ? undefined : ui.groups.find((g) => g.id === id));
export const tabById = (id: number) => ui.tabs.find((t) => t.id === id);
const membersOf = (group: number) => unpinnedTabs().filter((t) => t.group === group);

// ------------------------------------------------------------------ selection

/** Tabs selected with Shift+click, in the order they were selected. */
const [selected, setSelected] = createSignal<number[]>([]);
export const selection = selected;
export const clearSelection = () => setSelected([]);
// Tabs that closed or left the workspace on screen drop out of the selection.
createEffect(() => {
  const shown = new Set(shownTabs().map((t) => t.id));
  if (selected().some((id) => !shown.has(id))) setSelected((s) => s.filter((id) => shown.has(id)));
});

/** Shift+click: the first one also selects the active tab, so it starts the order. */
function toggleSelected(id: number) {
  setSelected((s) => {
    const start = s.length === 0 && ui.active !== null && ui.active !== id ? [ui.active] : s;
    return start.includes(id) ? start.filter((x) => x !== id) : [...start, id];
  });
}

/** The tabs a drag that starts on `id` takes: the selection if `id` is in it. */
function dragged(id: number): Payload {
  const s = selected();
  return { kind: "tab", ids: s.includes(id) ? s : [id] };
}

/** Web addresses of the tabs a drag carries, handed to other applications. */
const urlsOf = (p: Payload) =>
  carried(p)
    .map((t) => tabById(t)?.url ?? "")
    .filter((u) => /^(https?|file):/.test(u));

/** The rows (and tiles) of the tabs a drag carries. */
const carriedRows = (p: Payload) =>
  carried(p)
    .map((t) => document.querySelector<HTMLElement>(`[data-id="${t}"]`))
    .filter((x): x is HTMLElement => !!x);

const tabSource = (id: number) => ({
  payload: () => dragged(id),
  urls: urlsOf,
  extra: (p: Payload) => (p.kind === "tab" ? p.ids.length - 1 : 0),
  lifted: carriedRows,
});

/** A group dragged by its header takes its header and all its tabs; the image counts them. */
const groupSource = (id: number) => ({
  payload: (): Payload => ({ kind: "group", id }),
  urls: urlsOf,
  extra: (p: Payload) => carried(p).length,
  lifted: (p: Payload) => [...document.querySelectorAll<HTMLElement>(`.tabs > [data-group="${id}"]`), ...carriedRows(p)],
});

// Shift over a tab during a drag adds it (see interact.ts).
onShiftAdd((el) => {
  const id = Number(el.closest<HTMLElement>(".tab, .tile")?.dataset.id);
  return Number.isFinite(id) && id > 0 ? id : null;
});

// ------------------------------------------------------------------ rows and slots

/** A row of the list: a tab, or a group's header. */
type Item = UiTab | Group;
const isGroup = (item: Item): item is Group => "collapsed" in item;
/** The key of an item's row, as `rowKey` reads it from the element. */
const itemKey = (item: Item) => (isGroup(item) ? `g${item.id}` : `t${item.id}`);

/**
 * The rows in order: ungrouped tabs, and each group's header followed by its tabs (only
 * the active one while the group is collapsed). Store objects keep their identity across
 * pushes, so `<For>` keeps the DOM nodes.
 */
const items = createMemo<Item[]>(() => {
  const out: Item[] = [];
  let previous: number | null = null;
  for (const tab of unpinnedTabs()) {
    const group = groupById(tab.group);
    if (group && tab.group !== previous) out.push(group);
    previous = tab.group;
    if (!group?.collapsed || tab.id === ui.active) out.push(tab);
  }
  return out;
});

/** Where dragged tabs would land: before tab `before` (`null`: the end), in `group`;
 * `index` is the row they would take, used to make room. */
interface Slot {
  index: number;
  before: number | null;
  group: number | null;
}
const [slot, setSlot] = createSignal<Slot | null>(null);
createEffect(() => {
  if (!drag()) setSlot(null);
});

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
 */
function slotFromY(clientY: number, payload: Payload): Slot {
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
  }
  return end;
}

/**
 * Moves tabs `ids`, in order, to `place` in `workspace` (by default the one listed),
 * unpinning them first. A drop in a peeked workspace then switches to it. Returns how
 * many commands were sent.
 */
export function moveTabs(ids: number[], place: { before: number | null; group: number | null }, workspace = viewedWorkspace()) {
  // A dragged tab cannot be its own landmark: land before the next tab not dragged.
  let before = place.before;
  while (before !== null && ids.includes(before)) before = nextTab(before);
  let sent = 0;
  for (const id of ids) {
    if (tabById(id)?.pinned) {
      send({ cmd: "set_pinned", id, pinned: false });
      sent++;
    }
    send({ cmd: "move_tab", id, before, workspace, group: place.group });
    sent++;
  }
  return sent + switchAfterPeek(workspace);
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
createEffect(() => {
  if (drag()) setLanding(null);
});

/** Whether tab `id` was dropped and waits for its landing (its row stays lifted). */
const isLanding = (id: number) => !!landing()?.tabs.includes(id);

/** Whether the row `item` is lifted out of the list by a drag carrying `payload`. */
function liftedBy(payload: Payload, item: Item): boolean {
  if (payload.kind === "tab") return !isGroup(item) && payload.ids.includes(item.id);
  if (payload.kind === "group") return isGroup(item) ? item.id === payload.id : item.group === payload.id;
  return false;
}

/**
 * Whether the row `item` slides down to open the gap where the dragged tabs or group
 * would land. The dragged rows themselves fold away while they are lifted (styles.css),
 * so the gap is the only space they take. While a drop lands, the gap stays as it was.
 */
function shiftOf(item: Item): "up" | "down" | null {
  const d = drag();
  if (!d) return landing()?.shifted.has(itemKey(item)) ? "down" : null;
  const s = slot();
  if (d.payload.kind === "workspace" || !s) return null;
  const k = items().indexOf(item);
  if (k < 0 || liftedBy(d.payload, item)) return null;
  return k >= s.index ? "down" : null;
}

/** Drops a drag carrying tabs or a group at height `y` of the list. */
function dropInList(p: Payload, y: number) {
  const place = slotFromY(y, p);
  const grab = drag()?.grab.y;
  const sent = p.kind === "tab" ? moveTabs(p.ids, place) : p.kind === "group" ? moveGroup(p.id, place.before) : 0;
  land(p, grab === undefined ? null : y - grab, sent);
}

const acceptsTabs = (p: Payload) => p.kind === "tab";
const acceptsRows = (p: Payload) => p.kind === "tab" || p.kind === "group";
const unpinnedIn = (p: Payload) => (p.kind === "tab" ? p.ids.filter((id) => !tabById(id)?.pinned) : []);

// ------------------------------------------------------------------ smooth layout changes

/** Duration and curve of the active tab's highlight (styles.css), shared by moving rows. */
const MOVE_MS = 240;
const SPRING = "cubic-bezier(0.22, 1.18, 0.36, 1)";
/** How long a row that leaves the list takes to fade where it was. */
const FADE_MS = 140;
/** Marks this module's animations, so only they are cancelled when a row moves again. */
const GLIDE = "glide";

const ROWS = ".tabs > .row, .pinned-grid > .tile";
const rowKey = (el: HTMLElement) => (el.dataset.group ? `g${el.dataset.group}` : `t${el.dataset.id}`);

interface Place {
  /** Position in the layout, without transforms (`offsetLeft`/`offsetTop`). */
  layoutX: number;
  layoutY: number;
  /** Where the row is seen now, transforms included (mid-glide it differs). */
  seen: DOMRect;
  el: HTMLElement;
}

/**
 * Remembers where the rows of the tab list are, and returns a function that, once the
 * list has changed, glides every row whose place in the layout changed from where it
 * was seen to its new place, with the highlight's duration and curve. Rows that left
 * the list fade where they were.
 *
 * A row is only animated when its layout place changed: the browser pushes state often
 * (titles, loading), and restarting a glide on each push would keep rows from settling.
 * A new glide replaces the row's previous one and starts from where the row is seen,
 * so an interrupted move continues instead of jumping back. Nothing is measured while
 * rows are dragged (they make room by themselves) or while a closing tab folds away
 * (the layout is animating already). Uses the Web Animations API, which the page's
 * Content-Security-Policy allows.
 *
 * A drop that lands (see `Landing`) settles on the push answering its last command
 * (`push`), or when it waited long enough (`push` false): with transitions held off,
 * the drag's layout is let go and every row glides from where it was seen, the dropped
 * ones from where they were let go, and the highlight comes back on the active row with
 * the same glide (in the drag's layout the active row paints it, styles.css).
 */
export function captureRows(push = true): () => void {
  if (drag()) return () => {};
  const l = landing();
  if (l && push && --l.pending > 0) return () => {};
  if (!l && document.querySelector(".tab.closing")) return () => {};
  const before = new Map<string, Place>();
  for (const el of document.querySelectorAll<HTMLElement>(ROWS)) {
    before.set(rowKey(el), { layoutX: el.offsetLeft, layoutY: el.offsetTop, seen: el.getBoundingClientRect(), el });
  }
  const dropped = new Set(l ? [...l.tabs.map((id) => `t${id}`), ...(l.group === null ? [] : [`g${l.group}`])] : []);
  return () => {
    const list = document.querySelector<HTMLElement>(".list");
    if (l) {
      list?.classList.add("settling");
      setLanding(null);
    }
    const after = new Set<string>();
    let activeDy = 0;
    for (const el of document.querySelectorAll<HTMLElement>(ROWS)) {
      const key = rowKey(el);
      after.add(key);
      const old = before.get(key);
      // Settling, rows that made room or were dropped move without a layout change.
      if (!old || (!l && old.layoutX === el.offsetLeft && old.layoutY === el.offsetTop)) continue;
      for (const a of el.getAnimations()) if (a.id === GLIDE) a.cancel();
      const now = el.getBoundingClientRect();
      const fromDrop = l?.top != null && dropped.has(key);
      const dx = fromDrop ? 0 : old.seen.left - now.left;
      const dy = (fromDrop && l?.top != null ? l.top : old.seen.top) - now.top;
      if (el.classList.contains("tab") && key === `t${ui.active}`) activeDy = dy;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
      const glide = el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "translate(0, 0)" }], {
        duration: MOVE_MS,
        easing: SPRING,
      });
      glide.id = GLIDE;
    }
    if (!list) return;
    if (l) settleHighlight(list, activeDy);
    // Rows that left (a group folded, a tab moved to another workspace) fade in place;
    // dropped rows already left with the drag.
    const box = list.getBoundingClientRect();
    for (const [key, old] of before) {
      if (after.has(key) || dropped.has(key) || old.el.isConnected || !old.el.classList.contains("row")) continue;
      const ghost = old.el.cloneNode(true) as HTMLElement;
      ghost.classList.add("row-ghost");
      ghost.classList.remove("active");
      ghost.style.setProperty("--x", `${old.seen.left - box.left}px`);
      ghost.style.setProperty("--y", `${old.seen.top - box.top + list.scrollTop}px`);
      ghost.style.setProperty("--w", `${old.seen.width}px`);
      list.append(ghost);
      ghost.animate([{ opacity: 1 }, { opacity: 0, transform: "translate(var(--x), var(--y)) scale(0.97)" }], {
        duration: FADE_MS,
        easing: "ease-in",
        fill: "forwards",
      }).onfinish = () => ghost.remove();
    }
  };
}

/**
 * Puts the highlight back on the active row after a landing, `dy` away from its place
 * (where the row is seen as its glide starts), then lets its own transition (the same
 * duration and curve) take it home with the row. `list` holds transitions off
 * (`settling`) until the start is drawn.
 */
function settleHighlight(list: HTMLElement, dy: number) {
  const highlight = list.querySelector<HTMLElement>(":scope > .highlight");
  const row = list.querySelector<HTMLElement>(`.tab[data-id="${ui.active}"]`);
  if (highlight) {
    highlight.classList.toggle("visible", !!row);
    if (row) {
      highlight.style.setProperty("--y", `${row.offsetTop + dy}px`);
      highlight.style.setProperty("--h", `${row.offsetHeight}px`);
    }
    // Applies the start (and the rows' let-go layout) while transitions are off.
    void highlight.offsetTop;
  }
  list.classList.remove("settling");
  if (highlight && row) highlight.style.setProperty("--y", `${row.offsetTop}px`);
}

/** Turns `el` into a text field to edit `value`; Enter or leaving saves, Escape cancels. */
export function editInline(el: HTMLElement, value: string, label: string, save: (value: string) => void) {
  const input = document.createElement("input");
  input.className = "inline-edit";
  input.value = value;
  input.setAttribute("aria-label", label);
  let done = false;
  const finish = (keep: boolean) => {
    if (done) return;
    done = true;
    const next = input.value.trim();
    input.replaceWith(el);
    if (keep && next && next !== value) save(next);
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("pointerdown", (e) => e.stopPropagation());
  input.addEventListener("blur", () => finish(true));
  el.replaceWith(input);
  input.focus();
  input.select();
}

/** The container a tab is in, if any. */
export const containerOf = (tab: UiTab): Container | undefined => {
  const session = tab.session;
  return session.kind === "container" ? ui.containers.find((c) => c.id === session.id) : undefined;
};

/** A tab's favicon; a tab in a container carries a dot in the container's colour. */
export function TabIcon(props: { tab: UiTab }) {
  const favicon = () => props.tab.favicon;
  return (
    <span class="tab-icon">
      <Switch
        fallback={
          <span class="favicon blank">
            <GlobeIcon />
          </span>
        }
      >
        <Match when={props.tab.loading}>
          <span class="spinner" role="img" aria-label="Loading" />
        </Match>
        <Match when={favicon()?.startsWith(FAVICON_PREFIX) && favicon()}>
          {(src) => <img class="favicon" alt="" src={src()} />}
        </Match>
      </Switch>
      <Show when={containerOf(props.tab)}>
        {(c) => <span class="container-mark" data-color={c().color} role="img" aria-label={`In container ${c().name}`} />}
      </Show>
    </span>
  );
}

/**
 * A press on a tab shows it at once without moving the keyboard focus (which would
 * release the press, see `Command::Activate`); a click gives the page the focus. Shift
 * selects instead, middle-click closes, Ctrl+click opens side by side.
 */
const tabPointer = (id: number) => ({
  onPointerDown: (e: PointerEvent) => {
    if (e.button === 0 && !e.ctrlKey && !e.shiftKey) send({ cmd: "activate", id, focus: false });
  },
  onClick: (e: MouseEvent) => {
    if (e.shiftKey) return toggleSelected(id);
    if (e.ctrlKey) return send({ cmd: "split_with", id });
    clearSelection();
    send({ cmd: "activate", id, focus: true });
  },
  onMouseDown: (e: MouseEvent) => {
    if (e.button === 1) closeTab(id);
  },
});

/** A pinned tab: a favicon tile in the grid above the tab list. */
function PinnedTile(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active || props.tab.id === ui.split;
  const label = () => props.tab.title || shownAddress(props.tab.url, false) || "New tab";
  const pointer = tabPointer(props.tab.id);
  return (
    <button
      ref={(el) => {
        draggable(el, tabSource(props.tab.id));
        target(el, {
          accepts: acceptsTabs,
          drop: (p, x) => {
            if (p.kind !== "tab") return;
            const r = el.getBoundingClientRect();
            const pinned = pinnedTabs();
            const after = (i: number) => pinned[i + 1]?.id ?? unpinnedTabs()[0]?.id ?? null;
            const index = pinned.findIndex((t) => t.id === props.tab.id);
            let before = x > r.left + r.width / 2 ? after(index) : props.tab.id;
            while (before !== null && p.ids.includes(before)) before = after(pinned.findIndex((t) => t.id === before));
            for (const id of p.ids) {
              if (!tabById(id)?.pinned) send({ cmd: "set_pinned", id, pinned: true });
              send({ cmd: "move_tab", id, before, workspace: viewedWorkspace(), group: null });
            }
          },
        });
      }}
      draggable="true"
      class="tile"
      classList={{
        active: active(),
        sleeping: props.tab.sleeping,
        selected: selected().includes(props.tab.id),
        waiting: props.tab.waiting && !active(),
      }}
      data-id={props.tab.id}
      role="tab"
      aria-selected={props.tab.id === ui.active}
      aria-label={label()}
      title={`${label()}\nShift+click to select, right-click for more`}
      onPointerDown={pointer.onPointerDown}
      onClick={pointer.onClick}
      onMouseDown={pointer.onMouseDown}
    >
      <TabIcon tab={props.tab} />
    </button>
  );
}

/** Pinned tiles; dropping unpinned tabs on the grid pins them. */
export function PinnedGrid() {
  return (
    <Show when={pinnedTabs().length > 0}>
      <div
        ref={(el) =>
          target(el, {
            accepts: (p) => unpinnedIn(p).length > 0,
            drop: (p) => unpinnedIn(p).forEach((id) => send({ cmd: "set_pinned", id, pinned: true })),
          })
        }
        class="pinned-grid"
        role="tablist"
        aria-label="Pinned tabs"
      >
        <For each={pinnedTabs()}>{(tab) => <PinnedTile tab={tab} />}</For>
      </div>
    </Show>
  );
}

/**
 * Opens a new tab; the glasses beside it open a private one, and a right-click offers
 * both and a private group. While unpinned tabs are dragged it becomes the place to drop
 * them to pin them: same size and place, so nothing moves under the pointer when a drag
 * starts.
 */
/** Opens the container picker below `button`; the browser draws it like every menu. */
function openContainerPicker(button: HTMLElement) {
  const r = button.getBoundingClientRect();
  button.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: r.left, clientY: r.bottom + 2 }));
}

export function NewTabRow() {
  // The shortcut for a container tab (Ctrl+Shift+E by default) shows the same picker.
  // Registered here, not when the module loads: this module and the menu's import each
  // other through the settings, so the menu's registry may not exist yet then.
  onPerform("container.picker", () => {
    const button = document.querySelector<HTMLElement>(".new-tab-row .new-container");
    if (button) openContainerPicker(button);
    else console.error("cannot show the container picker: the new tab row is not shown");
  });
  const pinning = () => {
    const d = drag();
    return !!d && unpinnedIn(d.payload).length > 0;
  };
  return (
    <div class="new-tab-row">
      <button
        ref={(el) =>
          target(el, {
            accepts: (p) => unpinnedIn(p).length > 0,
            drop: (p) => unpinnedIn(p).forEach((id) => send({ cmd: "set_pinned", id, pinned: true })),
          })
        }
        class="row new-tab"
        classList={{ "pin-zone": pinning() }}
        title="New tab (Ctrl+T)\nRight-click for a private tab or group"
        aria-label="New tab"
        onClick={() => send({ cmd: "new_tab" })}
      >
        <Show when={pinning()} fallback={<PlusIcon />}>
          <PinIcon />
        </Show>
        <span class="title">{pinning() ? "Drop here to pin" : "New tab"}</span>
      </button>
      <Show when={!pinning()}>
        <button
          class="icon small new-container"
          title="New tab in a container (Ctrl+Shift+E)"
          aria-label="New tab in a container"
          aria-haspopup="menu"
          onClick={(e) => openContainerPicker(e.currentTarget)}
        >
          <BoxIcon />
        </button>
        <button
          class="icon small new-private"
          title="New private tab (Ctrl+Shift+N)"
          aria-label="New private tab"
          onClick={() => send({ cmd: "new_private_tab" })}
        >
          <IncognitoIcon />
        </button>
      </Show>
    </div>
  );
}

/** The ribbon a bookmarked tab wears: hanging from the row's top edge, notched below. */
function Ribbon() {
  return (
    <svg viewBox="0 0 18 26" width="18" height="26" aria-hidden="true">
      <path d="M2 0 V24 L9 18.5 L16 24 V0" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round" />
    </svg>
  );
}

function Tab(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active;
  const host = () => shownAddress(props.tab.url, false);
  const label = () => props.tab.title || host() || "New tab";
  const group = () => groupById(props.tab.group);
  // The last tab of its group closes the group's card.
  const groupEnd = () => {
    if (group() === undefined) return false;
    const list = items();
    const next = list[list.findIndex((item) => !isGroup(item) && item.id === props.tab.id) + 1];
    return next === undefined || isGroup(next) || next.group !== props.tab.group;
  };
  const isPrivate = () => props.tab.session.kind === "private";
  const pointer = tabPointer(props.tab.id);
  const stop = (e: Event) => e.stopPropagation();
  return (
    <div
      // Not a drop target itself: the list finds the place from the layout (slotFromY).
      ref={(el) => draggable(el, tabSource(props.tab.id))}
      draggable="true"
      class="row tab"
      classList={{
        active: active(),
        sleeping: props.tab.sleeping,
        selected: selected().includes(props.tab.id),
        "in-group": group() !== undefined,
        "group-end": groupEnd(),
        waiting: props.tab.waiting && !active(),
        closing: closing().has(props.tab.id),
        landing: isLanding(props.tab.id),
        split: ui.split === props.tab.id,
        private: isPrivate(),
        "shift-up": shiftOf(props.tab) === "up",
        "shift-down": shiftOf(props.tab) === "down",
      }}
      data-id={props.tab.id}
      data-color={group()?.color}
      data-container={containerOf(props.tab)?.color}
      role="tab"
      aria-selected={active()}
      title={`${props.tab.title ? `${props.tab.title}\n${host()}` : host()}${isPrivate() ? "\nPrivate: nothing is kept once its session's last tab closes" : ""}${containerOf(props.tab) ? `\nIn container ${containerOf(props.tab)?.name}` : ""}\nShift+click to select, right-click for more`}
      onPointerDown={pointer.onPointerDown}
      onClick={pointer.onClick}
      onMouseDown={pointer.onMouseDown}
    >
      <TabIcon tab={props.tab} />
      <span class="title">{label()}</span>
      <Show when={props.tab.audible || props.tab.muted}>
        <button
          class="icon small audio"
          classList={{ muted: props.tab.muted }}
          title={props.tab.muted ? "Unmute tab" : "Mute tab"}
          aria-label={props.tab.muted ? "Unmute tab" : "Mute tab"}
          aria-pressed={props.tab.muted}
          draggable="false"
          onPointerDown={stop}
          onClick={(e) => {
            stop(e);
            send({ cmd: "set_muted", id: props.tab.id, muted: !props.tab.muted });
          }}
        >
          <Show when={props.tab.muted} fallback={<SpeakerIcon />}>
            <MutedIcon />
          </Show>
        </button>
      </Show>
      {/* Private pages are never bookmarked: a bookmark is kept on disk. */}
      <Show when={!isPrivate() && /^https?:\/\//.test(props.tab.url)}>
        <button
          class="ribbon"
          classList={{ on: props.tab.bookmarked }}
          title={props.tab.bookmarked ? "Remove bookmark" : "Bookmark this page"}
          aria-label={props.tab.bookmarked ? "Remove bookmark" : "Bookmark this page"}
          aria-pressed={props.tab.bookmarked}
          draggable="false"
          onPointerDown={stop}
          onClick={(e) => {
            stop(e);
            send({ cmd: "toggle_bookmark", id: props.tab.id });
          }}
        >
          <Ribbon />
        </button>
      </Show>
      <button
        class="icon small close"
        classList={{ "private-close": isPrivate() }}
        title={isPrivate() ? "Close private tab (Ctrl+W)" : "Close tab (Ctrl+W)"}
        aria-label={isPrivate() ? "Close private tab" : "Close tab"}
        draggable="false"
        onPointerDown={stop}
        onClick={(e) => {
          stop(e);
          closeTab(props.tab.id);
        }}
      >
        {/* A private tab shows its glyph here; on hover it cross-fades into the cross. */}
        <Show when={isPrivate()} fallback={<CloseIcon size={12} />}>
          <span class="glyph incognito">
            <IncognitoIcon size={14} />
          </span>
          <span class="glyph cross">
            <CloseIcon size={12} />
          </span>
        </Show>
      </button>
      <Show when={isPrivate()}>
        <span class="private-badge" aria-hidden="true">
          <IncognitoIcon size={10} />
        </span>
      </Show>
    </div>
  );
}

/** Turns a group's name into a text field to rename it (double-click, or its menu). */
export function renameGroup(id: number) {
  const name = document.querySelector<HTMLElement>(`.group-header[data-group="${id}"] .title`);
  const group = groupById(id);
  if (name && group) editInline(name, group.name, "Group name", (value) => send({ cmd: "rename_group", id, name: value }));
}

function GroupHeader(props: { group: Group }) {
  const count = () => membersOf(props.group.id).length;
  // A collapsed group still shows its active tab below the header; the card then
  // continues into that row instead of ending at the header.
  const joined = () => {
    const list = items();
    const next = list[list.indexOf(props.group) + 1];
    return next !== undefined && !isGroup(next) && next.group === props.group.id;
  };
  const toggle = () => send({ cmd: "set_group_collapsed", id: props.group.id, collapsed: !props.group.collapsed });
  return (
    <div
      ref={(el) => {
        draggable(el, groupSource(props.group.id));
        target(el, {
          accepts: acceptsRows,
          over: (p, _x, y) => setSlot(slotFromY(y, p)),
          // Only tabs open a collapsed group: a group never lands inside another.
          dwell: {
            ms: EXPAND_DWELL_MS,
            run: (p) => p.kind === "tab" && props.group.collapsed && toggle(),
          },
          drop: (p, _x, y) => dropInList(p, y),
        });
      }}
      draggable="true"
      class="row group-header"
      classList={{
        collapsed: props.group.collapsed,
        joined: joined(),
        private: props.group.private !== null,
        landing: landing()?.group === props.group.id,
        "shift-up": shiftOf(props.group) === "up",
        "shift-down": shiftOf(props.group) === "down",
      }}
      data-color={props.group.color}
      data-group={props.group.id}
      role="button"
      aria-expanded={!props.group.collapsed}
      title={`${props.group.name}: ${count()} tab${count() === 1 ? "" : "s"}${props.group.private !== null ? ", one private session" : ""}\nClick to ${props.group.collapsed ? "expand" : "collapse"}, double-click to rename, drag to move`}
      onClick={toggle}
      onDblClick={(e) => {
        e.stopPropagation();
        renameGroup(props.group.id);
      }}
    >
      <span class="chevron">
        <ChevronDownIcon />
      </span>
      <Show
        when={props.group.private !== null}
        fallback={
          <span class="group-folder">
            <Show when={props.group.collapsed} fallback={<FolderOpenIcon />}>
              <FolderIcon />
            </Show>
          </span>
        }
      >
        <span class="group-glyph" aria-label="Private group">
          <IncognitoIcon />
        </span>
      </Show>
      <span class="title">
        {props.group.name}
      </span>
    </div>
  );
}

/** The rows of the list; dropping on empty space below them puts tabs or a group at the end. */
export function TabRows() {
  return (
    <div
      ref={(el) =>
        target(el, {
          accepts: acceptsRows,
          over: (p, _x, y) => setSlot(slotFromY(y, p)),
          drop: (p, _x, y) => dropInList(p, y),
        })
      }
      class="tabs"
      role="tablist"
      aria-label="Tabs"
    >
      <For each={items()}>{(item) => (isGroup(item) ? <GroupHeader group={item} /> : <Tab tab={item} />)}</For>
    </div>
  );
}
