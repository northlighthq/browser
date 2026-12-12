// Smooth layout changes of the tab list: rows glide from where they were seen to their
// new places, rows that left fade or collapse where they were, a group that opens unfolds its tabs
// from under its row and one that closes folds them back, and a drop that lands lets the
// drag's layout go in one glide.

import { moveHighlight } from "../../app/highlight";
import { drag } from "../../app/interact";
import { ui } from "../../app/store";
import { landing, setLanding } from "./state";
import { MOTION, SPRING } from "../../app/motion";

// ------------------------------------------------------------------ smooth layout changes

/** Duration and curve of the active tab's highlight (styles/tabs.css), shared by moving rows. */
const MOVE_MS = MOTION.enter;
/** How long a row that leaves the list takes to fade where it was. */
const FADE_MS = MOTION.exit;
/** Marks this module's animations, so only they are cancelled when a row moves again. */
const GLIDE = "glide";

// The new tab row after the last tab moves with the rows.
const ROWS = ".tabs > .row, .tabs + .new-tab-row, .pinned-grid > .tile";
/** With reduced motion rows take their new places at once. */
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
const rowKey = (el: HTMLElement) =>
  el.dataset.group ? `g${el.dataset.group}` : el.dataset.id ? `t${el.dataset.id}` : "new-tab-row";

interface Place {
  /** Position in the layout, without transforms (`offsetLeft`/`offsetTop`). */
  layoutX: number;
  layoutY: number;
  /** Where the row is seen now, transforms included (mid-glide it differs). */
  seen: DOMRect;
  el: HTMLElement;
  /** The row's opacity while one of its glides runs (a tab unfolding fades in). */
  opacity: number;
  /** For a group's row, whether the group was collapsed. */
  collapsed: boolean;
  /** For a tab's row, its group (`data-group` of the row above it), if any. */
  group: string | null;
  /** The key of the row below it, if any. */
  next: string | null;
}

/** Where row `el` is now: in the layout, on screen, its opacity and group. */
function placeOf(el: HTMLElement): Place {
  const gliding = el.getAnimations().some((a) => a.id === GLIDE);
  return {
    layoutX: el.offsetLeft,
    layoutY: el.offsetTop,
    seen: el.getBoundingClientRect(),
    el,
    opacity: gliding ? Number(getComputedStyle(el).opacity) : 1,
    collapsed: el.classList.contains("collapsed"),
    group: groupOfRow(el),
    next: nextRowOf(el),
  };
}

/** The key of the row below row `el`: the next one in its list, or the new tab row after the last tab. */
function nextRowOf(el: HTMLElement): string | null {
  const next = el.nextElementSibling ?? (el.parentElement?.classList.contains("tabs") ? el.parentElement.nextElementSibling : null);
  return next instanceof HTMLElement && next.matches(ROWS) ? rowKey(next) : null;
}

/** The group of a tab's row, read from the header above it (`null`: in no group). */
function groupOfRow(el: HTMLElement): string | null {
  if (!el.classList.contains("in-group")) return null;
  for (let at = el.previousElementSibling; at; at = at.previousElementSibling) {
    if (at instanceof HTMLElement && at.classList.contains("group-header")) return at.dataset.group ?? null;
  }
  return null;
}

/** The headers, by group, of the groups that opened and of those that closed. */
function foldsOf(before: Map<string, Place>) {
  const opened = new Map<string, Place>();
  const closed = new Map<string, Place>();
  for (const el of document.querySelectorAll<HTMLElement>(".tabs > .group-header")) {
    const old = before.get(rowKey(el));
    const group = el.dataset.group;
    if (!old || group === undefined) continue;
    const collapsed = el.classList.contains("collapsed");
    if (old.collapsed && !collapsed) opened.set(group, old);
    if (!old.collapsed && collapsed) closed.set(group, old);
  }
  return { opened, closed };
}

/**
 * Remembers where the rows of the tab list are, and returns a function that, once the
 * list has changed, glides every row whose place in the layout changed from where it
 * was seen to its new place, with the highlight's duration and curve. Rows that left
 * the list fade where they were, or, when the row below moves up into their place,
 * collapse with its glide's duration and curve, so that it closes the gap as the row
 * shrinks and is never drawn over it.
 *
 * A row is only animated when its layout place changed: the browser pushes state often
 * (titles, loading), and restarting a glide on each push would keep rows from settling.
 * A new glide replaces the row's previous one and starts from where the row is seen,
 * so an interrupted move continues instead of jumping back. Nothing is measured while
 * a closing tab folds away (the layout is animating already). While rows are dragged
 * they make room by themselves, so only a group that dwelling tabs opened unfolds (see
 * `unfoldDuringDrag`). With reduced motion nothing moves. Uses the Web Animations API,
 * which the page's Content-Security-Policy allows.
 *
 * A group that opens unfolds: its tabs glide down from under its row, fading in, with
 * the rows below; one that closes folds them back up into it, fading out. All of it
 * moves with one duration and curve, so the tabs never cross the rows below them.
 *
 * A drop that lands (see `Landing`) settles on the push answering its last command
 * (`push`), or when it waited long enough (`push` false): with transitions held off,
 * the drag's layout is let go and every row glides from where it was seen, the dropped
 * ones from where they were let go, and the highlight comes back on the active row with
 * the same glide (in the drag's layout the active row paints it, styles/tabs.css).
 */
export function captureRows(push = true): () => void {
  if (drag()) return unfoldDuringDrag();
  const l = landing();
  if (l && push && --l.pending > 0) return () => {};
  if (!l && document.querySelector(".tab.closing")) return () => {};
  const before = new Map<string, Place>();
  for (const el of document.querySelectorAll<HTMLElement>(ROWS)) before.set(rowKey(el), placeOf(el));
  const dropped = new Set(l ? [...l.tabs.map((id) => `t${id}`), ...(l.group === null ? [] : [`g${l.group}`])] : []);
  return () => {
    const list = document.querySelector<HTMLElement>(".list");
    if (l) {
      list?.classList.add("settling");
      setLanding(null);
    }
    if (reducedMotion.matches) {
      if (l && list) settleHighlight(list, 0);
      return;
    }
    const { opened, closed } = foldsOf(before);
    const after = new Set<string>();
    let activeDy = 0;
    for (const el of document.querySelectorAll<HTMLElement>(ROWS)) {
      const key = rowKey(el);
      after.add(key);
      const old = before.get(key);
      // A tab shown because its group opened unfolds from under the group's row.
      const header = old ? undefined : opened.get(groupOfRow(el) ?? "");
      if (header) {
        unfold(el, header.seen.top - el.getBoundingClientRect().top, "transform");
        continue;
      }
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
    // Rows that left fade in place (the workspace shown changed), collapse as the row
    // below them comes up (a tab the browser closed, one moved to another workspace) or
    // fold up into their group's row (the group closed); dropped rows already left with
    // the drag. Rows that left one after another collapse as one block: each also
    // rises to the top of the first, so the row below, which comes up to there, never
    // passes over any of them.
    const box = list.getBoundingClientRect();
    const left = (key: string) => !after.has(key) && !dropped.has(key);
    /** The first row below row `key` that stays, past the rows that left with it. */
    const stayingBelow = (key: string) => {
      let next = before.get(key)?.next ?? null;
      for (let n = 0; next !== null && left(next) && n < before.size; n++) next = before.get(next)?.next ?? null;
      return next === null || left(next) ? undefined : next;
    };
    /** Where each block of rows that left above a row that stays began, by that row. */
    const blockTop = new Map<string, number>();
    for (const [key, old] of before) {
      const below = left(key) ? stayingBelow(key) : undefined;
      if (below !== undefined) blockTop.set(below, Math.min(blockTop.get(below) ?? Infinity, old.seen.top));
    }
    for (const [key, old] of before) {
      if (after.has(key) || dropped.has(key) || old.el.isConnected || !old.el.classList.contains("row")) continue;
      const ghost = old.el.cloneNode(true) as HTMLElement;
      ghost.classList.add("row-ghost");
      ghost.classList.remove("active");
      ghost.style.setProperty("--x", `${old.seen.left - box.left}px`);
      ghost.style.setProperty("--y", `${old.seen.top - box.top + list.scrollTop}px`);
      ghost.style.setProperty("--w", `${old.seen.width}px`);
      list.append(ghost);
      const header = closed.get(old.group ?? "");
      const belowKey = stayingBelow(key);
      const below = belowKey === undefined ? undefined : before.get(belowKey);
      const closesGap = below !== undefined && below.el.isConnected && below.el.offsetTop < below.layoutY;
      const rise = (blockTop.get(belowKey ?? "") ?? old.seen.top) - old.seen.top;
      const fade = header
        ? ghost.animate(
            [
              { opacity: old.opacity, transform: "translate(var(--x), var(--y))" },
              { opacity: 0, transform: `translate(var(--x), calc(var(--y) + ${header.seen.top - old.seen.top}px))` },
            ],
            { duration: MOVE_MS, easing: SPRING, fill: "forwards" },
          )
        : closesGap
          ? ghost.animate(
              [
                { opacity: old.opacity, height: `${old.seen.height}px` },
                { opacity: 0, height: "0px", transform: `translate(calc(var(--x) - 8px), calc(var(--y) + ${rise}px))` },
              ],
              { duration: MOVE_MS, easing: SPRING, fill: "forwards" },
            )
          : ghost.animate([{ opacity: old.opacity }, { opacity: 0, transform: "translate(var(--x), var(--y)) scale(0.97)" }], {
              duration: FADE_MS,
              easing: "ease-in",
              fill: "forwards",
            });
      fade.onfinish = () => ghost.remove();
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
    moveHighlight(highlight, row, dy);
    // Applies the start (and the rows' let-go layout) while transitions are off.
    void highlight.offsetTop;
  }
  list.classList.remove("settling");
  if (highlight && row) highlight.style.setProperty("--y", `${row.offsetTop}px`);
}

/**
 * Unfolds tab row `el` from `dy` pixels above its place (where its group's row was
 * seen), fading in, with the glide's duration and curve. `property` is `transform`, or
 * `translate` while a drag moves rows with their transform (styles/drag.css): the two
 * compose.
 */
function unfold(el: HTMLElement, dy: number, property: "transform" | "translate") {
  for (const a of el.getAnimations()) if (a.id === GLIDE) a.cancel();
  const [from, to] = property === "transform" ? [`translate(0, ${dy}px)`, "translate(0, 0)"] : [`0 ${dy}px`, "0 0"];
  const glide = el.animate(
    [
      { [property]: from, opacity: 0 },
      { [property]: to, opacity: 1 },
    ],
    { duration: MOVE_MS, easing: SPRING },
  );
  glide.id = GLIDE;
}

/**
 * During a drag only a group that dwelling tabs opened changes the layout: its tabs
 * unfold and the rows below glide down to their new places. Rows that make room keep
 * their transform (styles/drag.css), so these glides move the `translate` property,
 * which composes with it; places are compared in the layout, transforms aside.
 */
function unfoldDuringDrag(): () => void {
  if (reducedMotion.matches) return () => {};
  const before = new Map<string, Place>();
  for (const el of document.querySelectorAll<HTMLElement>(".tabs > .row")) before.set(rowKey(el), placeOf(el));
  return () => {
    const { opened } = foldsOf(before);
    if (opened.size === 0) return;
    for (const el of document.querySelectorAll<HTMLElement>(".tabs > .row")) {
      const old = before.get(rowKey(el));
      if (!old) {
        const header = opened.get(groupOfRow(el) ?? "");
        if (header) unfold(el, header.layoutY - el.offsetTop, "translate");
        continue;
      }
      const dy = old.layoutY - el.offsetTop;
      if (Math.abs(dy) < 1 || el.classList.contains("drag-source")) continue;
      for (const a of el.getAnimations()) if (a.id === GLIDE) a.cancel();
      const glide = el.animate([{ translate: `0 ${dy}px` }, { translate: "0 0" }], { duration: MOVE_MS, easing: SPRING });
      glide.id = GLIDE;
    }
  };
}
