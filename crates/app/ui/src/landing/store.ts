// The new tab page's state: what the browser last answered, and what the page shows
// while the user edits (ADR 0071).

import { createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import type { LandingKind } from "../bindings/LandingKind";
import type { LandingState } from "../bindings/LandingState";
import { glideBoard, rectsOfWidgets } from "./flip";
import type { Cell } from "./grid";

export const [page, setPage] = createStore<{ state: LandingState | null }>({ state: null });

/** Shows the browser's answer, keeping each widget's element (keyed by id). */
export function show(next: LandingState) {
  const before = rectsOfWidgets();
  setPage("state", reconcile(next, { key: "id", merge: false }));
  // Every widget goes to its new place from where it was: a widget of a new layout
  // comes from where the old one of its kind stood, and a change of density or
  // alignment moves the ones that kept their cells.
  queueMicrotask(() => glideBoard(before));
}

/** The page is in edit mode. */
export const [editing, setEditing] = createSignal(false);

/** Where the other widgets stand while one is dragged or resized, by id. */
export const [preview, setPreview] = createSignal<ReadonlyMap<number, Cell>>(new Map());

/** The widget being dragged or resized, and where it would land. */
export const [held, setHeld] = createSignal<{ id: number; target: Cell } | null>(null);

/** A message for the user: what the browser refused, or what was done. */
export const [toast, setToast] = createSignal<{ text: string; error: boolean } | null>(null);

let toastTimer = 0;
export function say(text: string, error = false) {
  setToast({ text, error });
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => setToast(null), error ? 5000 : 2400);
}

/** The system asks for reduced motion. */
export const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

/** The sizes `kind` can take, `[min w, min h, max w, max h]`. */
export function limitsOf(kind: LandingKind): [number, number, number, number] {
  const l = page.state?.limits[kind];
  return l ? [l[0], l[1], l[2], l[3]] : [1, 1, 12, 24];
}

/** What a widget of `kind` is called on the page. */
export const KIND_NAMES: Record<LandingKind, string> = {
  clock: "Clock",
  search: "Search",
  favourites: "Favourites",
  recent: "Recent tabs",
  workspaces: "Workspaces",
  notes: "Notes",
  todo: "To-do list",
  stats: "Shield and sleep",
  plugin: "Plugin widget",
};
