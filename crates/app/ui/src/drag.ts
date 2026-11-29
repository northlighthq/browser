// Reordering tabs by dragging them within their group (pinned or not). Pointer events
// are used instead of HTML drag and drop so the row can be styled while it moves.

import { createSignal } from "solid-js";
import type { UiTab } from "./bindings/UiTab";

export type Group = "pinned" | "others";

export interface TabDrag {
  id: number;
  group: Group;
  startY: number;
  /** Becomes true once the pointer has moved far enough to count as a drag. */
  moving: boolean;
  /** The tab to drop before (`null`: end of the list), or `undefined` without a target. */
  before: number | null | undefined;
}

/** Pointer travel, in px, before a press on a tab becomes a drag. */
export const DRAG_THRESHOLD = 5;

export const [drag, setDrag] = createSignal<TabDrag | null>(null);

export const groupOf = (tab: UiTab): Group => (tab.pinned ? "pinned" : "others");

/**
 * The `before` target meaning "after the last tab of `group`": the first tab of the next
 * group, or the end of the list. `tabs` is the full list in order, pinned tabs first.
 */
export function groupEnd(tabs: readonly UiTab[], group: Group): number | null {
  if (group === "others") return null;
  return tabs.find((t) => !t.pinned)?.id ?? null;
}

/** The `before` target for a drop on `over`, in its upper (`after` false) or lower half. */
export function dropTarget(tabs: readonly UiTab[], over: UiTab, after: boolean): number | null {
  if (!after) return over.id;
  const group = groupOf(over);
  const index = tabs.findIndex((t) => t.id === over.id);
  const next = tabs[index + 1];
  return next && groupOf(next) === group ? next.id : groupEnd(tabs, group);
}

/** Whether dropping `id` before `before` would leave the order unchanged. */
export function isNoop(tabs: readonly UiTab[], id: number, before: number | null): boolean {
  const index = tabs.findIndex((t) => t.id === id);
  if (before === id) return true;
  const next = tabs[index + 1];
  return before === null ? index === tabs.length - 1 : next?.id === before;
}
