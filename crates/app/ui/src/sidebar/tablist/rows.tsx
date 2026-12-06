// The rows of the tab list: tabs, and each group shown as a header followed by its tabs.

import { For, Show } from "solid-js";
import { shownAddress } from "../../app/address";
import type { Group } from "../../bindings/Group";
import type { UiTab } from "../../bindings/UiTab";
import { send } from "../../app/bridge";
import { editInline } from "../../app/editinline";
import { AppWindowIcon, ChevronDownIcon, CloseIcon, FolderIcon, FolderOpenIcon, IncognitoIcon, MutedIcon, PlusIcon, SpeakerIcon } from "../../components/icons";
import { draggable, target } from "../../app/interact";
import { closeTab, closing, ui } from "../../app/store";
import {
  acceptsRows,
  dropInList,
  groupById,
  groupSource,
  isGroup,
  isLanding,
  items,
  landing,
  membersOf,
  selected,
  setSlot,
  shiftOf,
  slotFromY,
  tabPointer,
  tabSource,
} from "./state";
import { containerOf, TabIcon } from "./tabicon";
import "./keys";

/** How long dragged tabs rest on a collapsed group before it opens, in ms. */
const EXPAND_DWELL_MS = 550;

/** The ribbon a bookmarked tab wears: hanging from the row's top edge, notched below. */
function Ribbon() {
  return (
    <svg viewBox="0 0 12 18" width="12" height="18" aria-hidden="true">
      <path d="M0 0 H12 V18 L6 13 L0 18 Z" fill="currentColor" />
    </svg>
  );
}

function Tab(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active;
  const host = () => shownAddress(props.tab.url, false);
  const label = () => props.tab.title || host() || "New tab";
  const group = () => groupById(props.tab.group);
  // The last tab of its group ends the group's guide. A tab whose row collapses as it
  // closes hands the end over at once, so the end's margin moves while the row collapses.
  const groupEnd = () => {
    if (group() === undefined) return false;
    const list = items().filter((item) => isGroup(item) || item.id === props.tab.id || !closing().has(item.id));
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
      tabIndex={active() ? 0 : -1}
      title={`${props.tab.title ? `${props.tab.title}\n${host()}` : host()}${isPrivate() ? "\nPrivate: nothing is kept once its session's last tab closes" : ""}${containerOf(props.tab) ? `\nIn container ${containerOf(props.tab)?.name}` : ""}${props.tab.from_program ? "\nOpened by another program" : ""}\nCtrl+click to select, Shift+click to select a range, right-click for more`}
      onPointerDown={pointer.onPointerDown}
      onClick={pointer.onClick}
      onMouseDown={pointer.onMouseDown}
    >
      <TabIcon tab={props.tab} />
      <span class="title">{label()}</span>
      {/* Another program handed its address over: said for as long as the tab is open. */}
      <Show when={props.tab.from_program}>
        <span class="program-mark" role="img" aria-label="Opened by another program" title="Opened by another program">
          <AppWindowIcon size={12} />
        </span>
      </Show>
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
  const isPrivate = () => props.group.private !== null;
  const setCollapsed = (collapsed: boolean) => {
    if (collapsed !== props.group.collapsed) send({ cmd: "set_group_collapsed", id: props.group.id, collapsed });
  };
  const toggle = () => setCollapsed(!props.group.collapsed);
  const rename = () => renameGroup(props.group.id);
  // The row is a button: Enter and Space open or close the folder, the arrows open
  // (right) or close (left) it as in a tree, F2 renames it; the menu key opens its menu.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.target !== e.currentTarget || e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === "Enter" || e.key === " ") toggle();
    else if (e.key === "ArrowLeft") setCollapsed(true);
    else if (e.key === "ArrowRight") setCollapsed(false);
    else if (e.key === "F2") rename();
    else return;
    e.preventDefault();
  };
  const stop = (e: Event) => e.stopPropagation();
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
        private: isPrivate(),
        landing: landing()?.group === props.group.id,
        "shift-up": shiftOf(props.group) === "up",
        "shift-down": shiftOf(props.group) === "down",
      }}
      data-color={props.group.color}
      data-group={props.group.id}
      role="button"
      // The list is one stop in the Tab order, the active tab, which a collapsed folder
      // still shows; the arrow keys reach folder rows (keys.ts).
      tabIndex={-1}
      aria-expanded={!props.group.collapsed}
      aria-label={`${props.group.name}, group of ${count()} tab${count() === 1 ? "" : "s"}${isPrivate() ? ", private" : ""}`}
      title={`${props.group.name}: ${count()} tab${count() === 1 ? "" : "s"}${isPrivate() ? ", one private session" : ""}\nClick to ${props.group.collapsed ? "expand" : "collapse"}, double-click or F2 to rename, drag to move`}
      onClick={toggle}
      onKeyDown={onKeyDown}
      onDblClick={(e) => {
        e.stopPropagation();
        rename();
      }}
    >
      <span class="group-icon" aria-hidden="true">
        <Show
          when={isPrivate()}
          fallback={
            <span class="group-folder">
              <span class="folder-open">
                <FolderOpenIcon />
              </span>
              <span class="folder-closed">
                <FolderIcon />
              </span>
            </span>
          }
        >
          <span class="group-glyph">
            <IncognitoIcon />
          </span>
        </Show>
        <span class="chevron">
          <ChevronDownIcon />
        </span>
      </span>
      <span class="title">{props.group.name}</span>
      <span class="group-end-slot">
        <span class="group-count" aria-hidden="true">
          {count()}
        </span>
        <button
          class="icon small group-add"
          title="New tab in this group"
          aria-label={`New tab in ${props.group.name}`}
          draggable="false"
          onPointerDown={stop}
          onDblClick={stop}
          onClick={(e) => {
            stop(e);
            send({ cmd: "new_tab_in_group", group: props.group.id });
          }}
        >
          <PlusIcon />
        </button>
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
      aria-orientation="vertical"
    >
      <For each={items()}>{(item) => (isGroup(item) ? <GroupHeader group={item} /> : <Tab tab={item} />)}</For>
    </div>
  );
}
