// The new tab page's grid preview (src/landing/grid.ts) against the cases the browser's
// own rule is tested with (crates/app/src/landing/grid.rs): the page's previews must
// show where the browser will put each widget. Run by `npm test` with Node's test
// runner.

import assert from "node:assert/strict";
import { test } from "node:test";
import { ROWS, arrange, firstFree, fits, overlaps } from "../src/landing/grid.ts";

const c = (x: number, y: number, w: number, h: number) => ({ x, y, w, h });

test("cells overlap only when they share a cell", () => {
  const a = c(0, 0, 4, 2);
  assert.ok(overlaps(a, c(3, 1, 2, 2)));
  assert.ok(!overlaps(a, c(4, 0, 2, 2)));
  assert.ok(!overlaps(a, c(0, 2, 4, 1)));
  assert.ok(overlaps(c(1, 0, 1, 1), a));
});

test("a cell fits only inside the grid and with a size", () => {
  assert.ok(fits(c(0, 0, 12, ROWS)));
  assert.ok(!fits(c(1, 0, 12, 1)));
  assert.ok(!fits(c(0, ROWS, 1, 1)));
  assert.ok(!fits(c(0, 0, 0, 1)));
  assert.ok(!fits(c(-1, 0, 1, 1)));
});

test("a widget put over another pushes it below", () => {
  const out = arrange([c(0, 0, 6, 2), c(0, 4, 6, 3)], 1, c(0, 1, 6, 3));
  assert.deepEqual(out, [c(0, 4, 6, 2), c(0, 1, 6, 3)]);
});

test("pushes cascade through the widgets below and nothing moves up", () => {
  const cells = [c(0, 0, 4, 2), c(0, 2, 4, 2), c(0, 4, 4, 2), c(6, 0, 4, 2)];
  assert.deepEqual(arrange(cells, 0, c(0, 0, 4, 3)), [c(0, 0, 4, 3), c(0, 3, 4, 2), c(0, 5, 4, 2), c(6, 0, 4, 2)]);
  assert.deepEqual(arrange([c(0, 0, 4, 2), c(0, 6, 4, 2)], 0, c(6, 0, 4, 2))?.[1], c(0, 6, 4, 2));
});

test("a push past the last row or a rectangle outside the grid is refused", () => {
  assert.equal(arrange([c(0, 0, 12, 2), c(0, ROWS - 2, 12, 2)], 0, c(0, ROWS - 3, 12, 2)), null);
  assert.equal(arrange([c(0, 0, 2, 2)], 0, c(11, 0, 2, 2)), null);
  assert.equal(arrange([c(0, 0, 2, 2)], 3, c(0, 0, 2, 2)), null);
});

test("the first free place is found in reading order", () => {
  const cells = [c(0, 0, 6, 2), c(6, 0, 6, 1)];
  assert.deepEqual(firstFree(cells, 6, 1), c(6, 1, 6, 1));
  assert.deepEqual(firstFree(cells, 12, 2), c(0, 2, 12, 2));
  assert.equal(firstFree([c(0, 0, 12, ROWS)], 1, 1), null);
  assert.equal(firstFree([], 13, 1), null);
});
