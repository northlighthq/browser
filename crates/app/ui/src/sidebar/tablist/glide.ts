// Smooth layout changes of the tab list: rows glide from where they were seen to their
// new places, rows that left fade where they were, and a drop that lands lets the drag's
// layout go in one glide.

import { moveHighlight } from "../../app/highlight";
import { drag } from "../../app/interact";
import { ui } from "../../app/store";
import { landing, setLanding } from "./state";

// ------------------------------------------------------------------ smooth layout changes

/** Duration and curve of the active tab's highlight (styles/tabs.css), shared by moving rows. */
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
 * the same glide (in the drag's layout the active row paints it, styles/tabs.css).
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
    moveHighlight(highlight, row, dy);
    // Applies the start (and the rows' let-go layout) while transitions are off.
    void highlight.offsetTop;
  }
  list.classList.remove("settling");
  if (highlight && row) highlight.style.setProperty("--y", `${row.offsetTop}px`);
}
