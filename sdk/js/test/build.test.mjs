// Golden tests of the static build: hand-written JSX fixtures against hand-written
// widget files, and every refused pattern against the message and line it must give.
// `cargo test -p plugins` checks the same widget files with the browser's validator.

import assert from "node:assert/strict";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { compileFile, main } from "../bin/build.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const fixtures = path.join(root, "test", "fixtures");

test("every fixture compiles to its hand-written widget files", async () => {
  const names = await readdir(fixtures);
  const produced = [];
  for (const source of names.filter((n) => n.endsWith(".tsx"))) {
    for (const outcome of await compileFile(path.join("test", "fixtures", source), root)) {
      assert.equal(outcome.kind, "widget", `${source}: ${JSON.stringify(outcome)}`);
      const expected = JSON.parse(await readFile(path.join(fixtures, `${outcome.id}.json`), "utf8"));
      assert.deepEqual(outcome.file, expected, `${source}: widget ${outcome.id}`);
      produced.push(`${outcome.id}.json`);
    }
  }
  // No expected file is left without the fixture that produces it.
  assert.deepEqual(produced.sort(), names.filter((n) => n.endsWith(".json")).sort());
});

// File, line, and part of the message. Each fixture marks the line it is reported at.
const errors = [
  ["style.tsx", 10, "<Text> has no style: plugins cannot set colours, fonts or sizes"],
  ["class-name.tsx", 10, "<Badge> has no className: there is no CSS"],
  ["function-prop.tsx", 10, "a function as prop label of <Meter>"],
  ["arithmetic.tsx", 10, "data.temp is a binding, filled in by the browser: a static widget cannot compute with it"],
  ["template.tsx", 9, "data.temp is a binding, filled in by the browser: a static widget cannot compute with it"],
  ["method.tsx", 10, "data.items.map is a binding, filled in by the browser: a static widget cannot call it"],
  ["html.tsx", 10, "<div> is not a component: a widget has no HTML or SVG"],
  ["unknown-prop.tsx", 9, "<Stack> has no prop align"],
  ["unknown-icon.tsx", 10, 'unknown icon "lock"'],
  ["outer-item.tsx", 14, "the item of an outer <For> (item.name) cannot be used inside an inner <For>"],
  ["no-data.tsx", 9, "data.temp is bound, but the widget declares no data source"],
  ["static-control.tsx", 9, "a <Toggle> in a static widget does nothing: handle onChange"],
  ["button-without-action.tsx", 9, "a <Button> in a static widget needs an action"],
  ["several-roots.tsx", 5, "a widget's layout must be one element, not 2: wrap them in a <Stack>"],
  ["duplicate-key.tsx", 10, 'key "refresh" is used twice'],
];

for (const [file, line, message] of errors) {
  test(`${file} is refused where it is written`, async () => {
    const outcomes = await compileFile(path.join("test", "errors", file), root);
    assert.equal(outcomes.length, 1);
    const [outcome] = outcomes;
    assert.equal(outcome.kind, "errors", JSON.stringify(outcome));
    assert.equal(outcome.problems.length, 1, JSON.stringify(outcome.problems));
    const [problem] = outcome.problems;
    assert.ok(problem.message.startsWith(`widget broken: ${message}`), problem.message);
    assert.match(problem.at, new RegExp(`^test/errors/${file.replace(".", "\\.")}:${line}:\\d+$`));
  });
}

const logic = [
  ["hook.tsx", "counter", 8, "useState"],
  ["handler.tsx", "clicker", 9, "onPress on <Button>"],
];

for (const [file, id, line, what] of logic) {
  test(`${file} is a logic widget, not an error`, async () => {
    const outcomes = await compileFile(path.join("test", "logic", file), root);
    assert.deepEqual(
      outcomes.map((o) => ({ ...o, at: o.at?.replace(/:\d+$/, "") })),
      [{ kind: "logic", id, what, at: `test/logic/${file}:${line}` }],
    );
  });
}

test("the command line writes widget files and tells errors from logic widgets", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "widgets-test-"));
  try {
    const lines = [];
    const log = (line) => lines.push(line);
    const fixture = (dir, file) => path.join("test", dir, file);

    assert.equal(await main(["--out", out, fixture("fixtures", "weather.tsx")], { cwd: root, log }), 0);
    assert.deepEqual(lines, []);
    const written = JSON.parse(await readFile(path.join(out, "now.json"), "utf8"));
    assert.deepEqual(written, JSON.parse(await readFile(path.join(fixtures, "now.json"), "utf8")));

    assert.equal(await main(["--out", out, fixture("logic", "hook.tsx")], { cwd: root, log }), 2);
    assert.match(lines.at(-1), /^logic: test\/logic\/hook\.tsx:8:\d+: widget counter uses useState, .*needs the plugin host \(not available yet\)$/);

    const status = await main(["--out", out, fixture("logic", "hook.tsx"), fixture("errors", "style.tsx")], { cwd: root, log });
    assert.equal(status, 1);
    assert.match(lines.at(-1), /^error: test\/errors\/style\.tsx:10:\d+: widget broken: <Text> has no style/);

    // The same id twice is refused, and nothing is written when anything failed.
    await rm(out, { recursive: true });
    assert.equal(await main(["--out", out, fixture("fixtures", "weather.tsx"), fixture("fixtures", "weather.tsx")], { cwd: root, log }), 1);
    assert.match(lines.at(-1), /widget id now is also used in/);
    await assert.rejects(readdir(out));

    assert.equal(await main([fixture("fixtures", "weather.tsx")], { cwd: root, log }), 1);
    assert.match(lines.at(-1), /^usage: /);
  } finally {
    await rm(out, { recursive: true, force: true });
  }
});

test("files that cannot be compiled say why", async () => {
  // Not valid TSX: esbuild's message, with its place.
  const syntax = await compileFile(path.join("test", "broken", "syntax.tsx"), root);
  assert.equal(syntax.length, 1);
  assert.equal(syntax[0].kind, "errors");
  assert.match(syntax[0].problems[0].at, /^test\/broken\/syntax\.tsx:6:\d+$/);
  // A module that exports no widget.
  const empty = await compileFile(path.join("test", "broken", "empty.tsx"), root);
  assert.deepEqual(empty, [
    { kind: "errors", id: undefined, problems: [{ message: "the file exports no widget", at: "test/broken/empty.tsx" }] },
  ]);
  // A module that throws while it is loaded.
  const throws = await compileFile(path.join("test", "broken", "throws.tsx"), root);
  assert.equal(throws[0].kind, "errors");
  assert.equal(throws[0].problems[0].message, "configuration missing");
  assert.match(throws[0].problems[0].at, /^test\/broken\/throws\.tsx:4:\d+$/);
});
