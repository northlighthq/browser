// The grid's rule, for the previews the page shows while the user drags a widget
// (ADR 0068). The browser applies every change itself (`landing::grid`) and the page
// animates to its answer; this copy only lets the other widgets make way before the
// pointer is let go. The two must agree: test/landing-grid.test.ts checks this copy
// against the cases `landing/grid.rs` tests.

export const COLUMNS = 12;
export const ROWS = 24;

export type Cell = { x: number; y: number; w: number; h: number };

export const overlaps = (a: Cell, b: Cell) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

export const fits = (c: Cell) => c.w >= 1 && c.h >= 1 && c.x >= 0 && c.y >= 0 && c.x + c.w <= COLUMNS && c.y + c.h <= ROWS;

/** `cell` moved down until it overlaps none of `laid`, or `null` past the last row. */
function settle(cell: Cell, laid: Cell[]): Cell | null {
  let c = { ...cell };
  for (;;) {
    const below = laid.filter((l) => overlaps(l, c)).map((l) => l.y + l.h);
    if (below.length === 0) return fits(c) ? c : null;
    c = { ...c, y: Math.max(...below) };
    if (!fits(c)) return null;
  }
}

/**
 * `cells` with the one at `index` put at `to`, and every other one that then overlaps a
 * widget moved down below it, in reading order; `null` when `to` leaves the grid or a
 * widget would be pushed past the last row.
 */
export function arrange(cells: Cell[], index: number, to: Cell): Cell[] | null {
  if (index < 0 || index >= cells.length || !fits(to)) return null;
  const out = cells.slice();
  out[index] = to;
  const order = cells
    .map((c, i) => ({ c, i }))
    .filter(({ i }) => i !== index)
    .sort((a, b) => a.c.y - b.c.y || a.c.x - b.c.x || a.i - b.i);
  const laid = [to];
  for (const { c, i } of order) {
    const placed = settle(c, laid);
    if (!placed) return null;
    out[i] = placed;
    laid.push(placed);
  }
  return out;
}

/** The first place, in reading order, where a `w` by `h` widget overlaps none of `cells`. */
export function firstFree(cells: Cell[], w: number, h: number): Cell | null {
  if (w < 1 || h < 1 || w > COLUMNS || h > ROWS) return null;
  for (let y = 0; y + h <= ROWS; y++) {
    for (let x = 0; x + w <= COLUMNS; x++) {
      const c = { x, y, w, h };
      if (cells.every((o) => !overlaps(o, c))) return c;
    }
  }
  return null;
}

/** `value` held to `min..=max`. */
export const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
