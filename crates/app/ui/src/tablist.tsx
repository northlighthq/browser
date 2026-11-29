// The tab list: pinned tiles, then the tabs of the workspace on screen, with each group
// shown as a header followed by its tabs.
//
// Tabs are moved by dragging (see interact.ts). Shift+click selects several tabs, in
// order, and dragging one of them takes them all; during a drag, Shift over another tab
// adds it. A group is dragged by its header and moves with all its tabs. While tabs or a
// group are dragged over the list, rows slide apart where they would land.

import { createEffect, createMemo, createSignal, For, Match, Show, Switch } from "solid-js";
import { shownAddress } from "./address";
import type { Group } from "./bindings/Group";
import type { UiTab } from "./bindings/UiTab";
import { send } from "./bridge";
import { ChevronDownIcon, CloseIcon, MutedIcon, PinIcon, PlusIcon, SpeakerIcon } from "./icons";
import { drag, draggable, onShiftAdd, type Payload, target } from "./interact";
import { closeTab, closing, FAVICON_PREFIX, openTabMenu, ui } from "./store";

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
createEffect(() => {
  if (!drag()) setPeek(null);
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
 * source node is removed.
 */
export const shownTabs = () => {
  const d = drag();
  const travelling = d ? carried(d.payload) : [];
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
 * unpinning them first. A drop in a peeked workspace then switches to it.
 */
export function moveTabs(ids: number[], place: { before: number | null; group: number | null }, workspace = viewedWorkspace()) {
  // A dragged tab cannot be its own landmark: land before the next tab not dragged.
  let before = place.before;
  while (before !== null && ids.includes(before)) before = nextTab(before);
  for (const id of ids) {
    if (tabById(id)?.pinned) send({ cmd: "set_pinned", id, pinned: false });
    send({ cmd: "move_tab", id, before, workspace, group: place.group });
  }
  if (peek() === workspace && workspace !== ui.activeWorkspace) send({ cmd: "switch_workspace", id: workspace, focus: true });
}

/**
 * Moves group `id` with all its tabs to just before tab `before` (`null`: the end) in
 * `workspace` (by default the one listed). A drop in a peeked workspace then switches
 * to it.
 */
export function moveGroup(id: number, before: number | null, workspace = viewedWorkspace()) {
  // The group cannot be its own landmark: land before the first tab after it.
  while (before !== null && tabById(before)?.group === id) before = nextTab(before);
  send({ cmd: "move_group", id, before, workspace });
  if (peek() === workspace && workspace !== ui.activeWorkspace) send({ cmd: "switch_workspace", id: workspace, focus: true });
}

/** Whether the row `item` is lifted out of the list by a drag carrying `payload`. */
function liftedBy(payload: Payload, item: Item): boolean {
  if (payload.kind === "tab") return !isGroup(item) && payload.ids.includes(item.id);
  if (payload.kind === "group") return isGroup(item) ? item.id === payload.id : item.group === payload.id;
  return false;
}

/**
 * Whether the row `item` slides down to open the gap where the dragged tabs or group
 * would land. The dragged rows themselves fold away while they are lifted (styles.css),
 * so the gap is the only space they take.
 */
function shiftOf(item: Item): "up" | "down" | null {
  const d = drag();
  const s = slot();
  if (!d || d.payload.kind === "workspace" || !s) return null;
  const k = items().indexOf(item);
  if (k < 0 || liftedBy(d.payload, item)) return null;
  return k >= s.index ? "down" : null;
}

/** Drops a drag carrying tabs or a group at height `y` of the list. */
function dropInList(p: Payload, y: number) {
  const place = slotFromY(y, p);
  if (p.kind === "tab") moveTabs(p.ids, place);
  else if (p.kind === "group") moveGroup(p.id, place.before);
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
 */
export function captureRows(): () => void {
  if (drag() || document.querySelector(".tab.closing")) return () => {};
  const before = new Map<string, Place>();
  for (const el of document.querySelectorAll<HTMLElement>(ROWS)) {
    before.set(rowKey(el), { layoutX: el.offsetLeft, layoutY: el.offsetTop, seen: el.getBoundingClientRect(), el });
  }
  return () => {
    const after = new Set<string>();
    for (const el of document.querySelectorAll<HTMLElement>(ROWS)) {
      const key = rowKey(el);
      after.add(key);
      const old = before.get(key);
      if (!old || (old.layoutX === el.offsetLeft && old.layoutY === el.offsetTop)) continue;
      for (const a of el.getAnimations()) if (a.id === GLIDE) a.cancel();
      const now = el.getBoundingClientRect();
      const dx = old.seen.left - now.left;
      const dy = old.seen.top - now.top;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
      const glide = el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "translate(0, 0)" }], {
        duration: MOVE_MS,
        easing: SPRING,
      });
      glide.id = GLIDE;
    }
    // Rows that left (a group folded, a tab moved to another workspace) fade in place.
    const list = document.querySelector<HTMLElement>(".list");
    if (!list) return;
    const box = list.getBoundingClientRect();
    for (const [key, old] of before) {
      if (after.has(key) || old.el.isConnected || !old.el.classList.contains("row")) continue;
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

export function TabIcon(props: { tab: UiTab }) {
  const favicon = () => props.tab.favicon;
  return (
    <Switch fallback={<span class="favicon blank" />}>
      <Match when={props.tab.loading}>
        <span class="spinner" role="img" aria-label="Loading" />
      </Match>
      <Match when={favicon()?.startsWith(FAVICON_PREFIX) && favicon()}>
        {(src) => <img class="favicon" alt="" src={src()} />}
      </Match>
    </Switch>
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
      onContextMenu={(e) => openTabMenu(e, props.tab.id)}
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
 * Opens a new tab. While unpinned tabs are dragged it becomes the place to drop them to
 * pin them: same size and place, so nothing moves under the pointer when a drag starts.
 */
export function NewTabRow() {
  const pinning = () => {
    const d = drag();
    return !!d && unpinnedIn(d.payload).length > 0;
  };
  return (
    <button
      ref={(el) =>
        target(el, {
          accepts: (p) => unpinnedIn(p).length > 0,
          drop: (p) => unpinnedIn(p).forEach((id) => send({ cmd: "set_pinned", id, pinned: true })),
        })
      }
      class="row new-tab"
      classList={{ "pin-zone": pinning() }}
      title="New tab (Ctrl+T)"
      aria-label="New tab"
      onClick={() => send({ cmd: "new_tab" })}
    >
      <Show when={pinning()} fallback={<PlusIcon />}>
        <PinIcon />
      </Show>
      <span class="title">{pinning() ? "Drop here to pin" : "New tab"}</span>
    </button>
  );
}

function Tab(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active;
  const host = () => shownAddress(props.tab.url, false);
  const label = () => props.tab.title || host() || "New tab";
  const group = () => groupById(props.tab.group);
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
        waiting: props.tab.waiting && !active(),
        closing: closing().has(props.tab.id),
        split: ui.split === props.tab.id,
        "shift-up": shiftOf(props.tab) === "up",
        "shift-down": shiftOf(props.tab) === "down",
      }}
      data-id={props.tab.id}
      data-color={group()?.color}
      role="tab"
      aria-selected={active()}
      title={`${props.tab.title ? `${props.tab.title}\n${host()}` : host()}\nShift+click to select, right-click for more`}
      onPointerDown={pointer.onPointerDown}
      onClick={pointer.onClick}
      onMouseDown={pointer.onMouseDown}
      onContextMenu={(e) => openTabMenu(e, props.tab.id)}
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
      <button
        class="icon small"
        title="Close tab (Ctrl+W)"
        aria-label="Close tab"
        draggable="false"
        onPointerDown={stop}
        onClick={(e) => {
          stop(e);
          closeTab(props.tab.id);
        }}
      >
        <CloseIcon size={12} />
      </button>
    </div>
  );
}

/** The group whose context menu is open, and where the pointer was. */
export const [groupMenu, setGroupMenu] = createSignal<{ id: number; x: number; y: number } | null>(null);

function GroupHeader(props: { group: Group }) {
  const count = () => membersOf(props.group.id).length;
  const toggle = () => send({ cmd: "set_group_collapsed", id: props.group.id, collapsed: !props.group.collapsed });
  let name!: HTMLSpanElement;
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
        "shift-up": shiftOf(props.group) === "up",
        "shift-down": shiftOf(props.group) === "down",
      }}
      data-color={props.group.color}
      data-group={props.group.id}
      role="button"
      aria-expanded={!props.group.collapsed}
      title={`${props.group.name}: ${count()} tab${count() === 1 ? "" : "s"}\nClick to ${props.group.collapsed ? "expand" : "collapse"}, double-click to rename, drag to move`}
      onClick={toggle}
      onDblClick={(e) => {
        e.stopPropagation();
        editInline(name, props.group.name, "Group name", (value) => send({ cmd: "rename_group", id: props.group.id, name: value }));
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        setGroupMenu({ id: props.group.id, x: e.clientX, y: e.clientY });
      }}
    >
      <span class="chevron">
        <ChevronDownIcon />
      </span>
      <span class="group-dot" />
      <span ref={name} class="title">
        {props.group.name}
      </span>
      <Show when={props.group.collapsed}>
        <span class="group-count">{count()}</span>
      </Show>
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
