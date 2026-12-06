// A section of the settings' sidebar opening or closing: its pages unfold from under
// its row while the rows below glide down, or fold back up into it while the rows below
// glide up, with the tab list's duration and curve (tablist/glide.ts). Only transforms
// and opacity move, so nothing is laid out again while it plays. A change during a fold
// starts from where each row is seen, so it turns back without a jump. With reduced
// motion rows take their places at once. Uses the Web Animations API, which the page's
// Content-Security-Policy allows.

/** The tab list's glide (styles/tabs.css, tablist/glide.ts). */
const MOVE_MS = 240;
const SPRING = "cubic-bezier(0.22, 1.18, 0.36, 1)";
/** Marks this module's animations, so only they are cancelled when a row moves again. */
const FOLD = "fold";

const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

/** The rows that move: every row of the tree but the highlight and leftover ghosts. */
const rowsOf = (list: HTMLElement) => [...list.querySelectorAll<HTMLElement>(":scope > [data-key]:not(.row-ghost)")];

interface Seen {
  el: HTMLElement;
  /** Where the row is seen now, transforms included. */
  top: number;
  opacity: number;
}

/**
 * Remembers where the rows of `list` are seen, and returns a function that, once the
 * rows changed, moves every row from there to its new place: rows that stayed glide, new
 * rows unfold from under their section's row, and rows that left fold up into it as
 * copies (`row-ghost`) that fade and are removed.
 */
export function captureFold(list: HTMLElement): () => void {
  if (reducedMotion.matches) return () => {};
  const before = new Map<string, Seen>();
  for (const el of rowsOf(list)) {
    const folding = el.getAnimations().some((a) => a.id === FOLD);
    before.set(el.dataset.key ?? "", {
      el,
      top: el.getBoundingClientRect().top,
      opacity: folding ? Number(getComputedStyle(el).opacity) : 1,
    });
  }
  return () => {
    const after = new Set<string>();
    /** The top of section `id`'s row: before the change, or now for a new one. */
    const sectionTop = (id: string | undefined) => {
      const row = id === undefined ? undefined : list.querySelector<HTMLElement>(`:scope > [data-key="s:${CSS.escape(id)}"]`);
      return row?.getBoundingClientRect().top;
    };
    for (const el of rowsOf(list)) {
      const key = el.dataset.key ?? "";
      after.add(key);
      const old = before.get(key);
      for (const a of el.getAnimations()) if (a.id === FOLD) a.cancel();
      const now = el.getBoundingClientRect().top;
      if (!old) {
        const from = sectionTop(el.dataset.section) ?? now;
        const fold = el.animate(
          [
            { transform: `translateY(${from - now}px)`, opacity: 0 },
            { transform: "translateY(0)", opacity: 1 },
          ],
          { duration: MOVE_MS, easing: SPRING },
        );
        fold.id = FOLD;
        continue;
      }
      const dy = old.top - now;
      if (Math.abs(dy) < 1 && old.opacity === 1) continue;
      const fold = el.animate(
        [
          { transform: `translateY(${dy}px)`, opacity: old.opacity },
          { transform: "translateY(0)", opacity: 1 },
        ],
        { duration: MOVE_MS, easing: SPRING },
      );
      fold.id = FOLD;
    }
    const box = list.getBoundingClientRect();
    for (const [key, old] of before) {
      if (after.has(key) || old.el.isConnected) continue;
      const ghost = old.el.cloneNode(true) as HTMLElement;
      ghost.classList.add("row-ghost");
      ghost.classList.remove("active");
      ghost.removeAttribute("data-key");
      ghost.setAttribute("aria-hidden", "true");
      // A copy of the active row would be a second stop in the Tab order while it fades.
      ghost.removeAttribute("tabindex");
      ghost.inert = true;
      const y = old.top - box.top + list.scrollTop;
      ghost.style.setProperty("--x", "0px");
      ghost.style.setProperty("--y", `${y}px`);
      ghost.style.setProperty("--w", `${list.clientWidth}px`);
      list.append(ghost);
      const to = sectionTop(old.el.dataset.section);
      const dy = to === undefined ? 0 : to - old.top;
      const fold = ghost.animate(
        [
          { opacity: old.opacity, transform: "translate(var(--x), var(--y))" },
          { opacity: 0, transform: `translate(var(--x), calc(var(--y) + ${dy}px))` },
        ],
        { duration: MOVE_MS, easing: SPRING, fill: "forwards" },
      );
      fold.onfinish = () => ghost.remove();
      fold.oncancel = () => ghost.remove();
    }
  };
}
