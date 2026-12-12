// Widgets glide to their new place instead of jumping: the element is measured where
// it was drawn, given its new place, measured again, and animated from the old
// rectangle to the new one with the Web Animations API (FLIP). Only `transform` moves
// it; a change of size also animates `width` and `height` of that one element, which
// keeps its text from stretching. Nothing animates under reduced motion.

import { reducedMotion } from "./store";

/** How long a widget takes to reach its place, in ms. */
export const GLIDE_MS = 260;
const EASING = "cubic-bezier(0.2, 0.8, 0.2, 1)";

/** Animates `el` from rectangle `from` to where it is drawn now. */
export function glideFrom(el: HTMLElement, from: DOMRect) {
  if (reducedMotion()) return;
  const to = el.getBoundingClientRect();
  const dx = from.left - to.left;
  const dy = from.top - to.top;
  const resized = Math.abs(from.width - to.width) > 0.5 || Math.abs(from.height - to.height) > 0.5;
  if (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5 && !resized) return;
  const start: Keyframe = { transform: `translate(${dx}px, ${dy}px)` };
  const end: Keyframe = { transform: "translate(0, 0)" };
  if (resized) {
    start["width"] = `${from.width}px`;
    start["height"] = `${from.height}px`;
    end["width"] = `${to.width}px`;
    end["height"] = `${to.height}px`;
  }
  for (const running of el.getAnimations()) running.cancel();
  el.animate([start, end], { duration: GLIDE_MS, easing: EASING });
}

/** Runs `change`, which moves or resizes `el`, and animates `el` to its new place. */
export function glide(el: HTMLElement, change: () => void) {
  const from = el.getBoundingClientRect();
  change();
  glideFrom(el, from);
}

/** Where each widget on the board is drawn now, by id, with its kind. */
export function rectsOfWidgets(): Map<string, { kind: string; rect: DOMRect }> {
  const rects = new Map<string, { kind: string; rect: DOMRect }>();
  for (const el of document.querySelectorAll<HTMLElement>(".board .widget")) {
    rects.set(el.dataset["id"] ?? "", { kind: el.dataset["kind"] ?? "", rect: el.getBoundingClientRect() });
  }
  return rects;
}

/**
 * Glides every widget from where `before` had it, or a new widget from where a gone one
 * of the same kind stood. A widget already moving (its own cell changed) is left to
 * that motion; a new one without a counterpart keeps its fade (`appear`).
 */
export function glideBoard(before: Map<string, { kind: string; rect: DOMRect }>) {
  if (reducedMotion() || before.size === 0) return;
  const now = [...document.querySelectorAll<HTMLElement>(".board .widget")];
  const ids = new Set(now.map((el) => el.dataset["id"] ?? ""));
  const gone = [...before].filter(([id]) => !ids.has(id)).map(([, v]) => v);
  for (const el of now) {
    const kept = before.get(el.dataset["id"] ?? "");
    if (kept) {
      if (el.getAnimations().length === 0) glideFrom(el, kept.rect);
      continue;
    }
    const i = gone.findIndex((g) => g.kind === el.dataset["kind"]);
    if (i < 0) continue;
    const [from] = gone.splice(i, 1);
    glideFrom(el, from!.rect);
  }
}

/** Fades `el` in as it joins the board. */
export function appear(el: HTMLElement) {
  if (reducedMotion()) return;
  el.animate(
    [
      { opacity: 0, transform: "scale(0.96)" },
      { opacity: 1, transform: "scale(1)" },
    ],
    { duration: GLIDE_MS, easing: EASING },
  );
}
