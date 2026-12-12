// The durations and curve scripts use (src/app/motion.ts) are the steps the style sheets
// use (src/styles/tokens.css); a step changed in one place only fails here. Run by
// `npm test` with Node's test runner.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { MOTION, SPRING } from "../src/app/motion.ts";

const tokens = readFileSync(new URL("../src/styles/tokens.css", import.meta.url), "utf8");
const token = (name: string) => tokens.match(new RegExp(`--${name}:\\s*([^;]+);`))?.[1]?.trim();

test("every motion step is the style sheets' step", () => {
  for (const [step, ms] of Object.entries(MOTION)) {
    assert.equal(token(`motion-${step}`), `${ms}ms`, `--motion-${step}`);
  }
});

test("the style sheets have no step the scripts lack", () => {
  const steps = [...tokens.matchAll(/--motion-([a-z]+):/g)].map((m) => m[1]);
  assert.deepEqual(steps.sort(), Object.keys(MOTION).sort());
});

test("the curve is the style sheets' spring", () => {
  assert.equal(token("spring"), SPRING);
});
