// Golden tests of the static build: hand-written JSX fixtures against hand-written
// widget files, and every refused pattern against the message and line it must give.
// `cargo test -p plugins` checks the same widget files with the browser's validator.

import assert from "node:assert/strict";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { bundleLogic, compileFile, main } from "../bin/build.mjs";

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

test("sources that import the SDK by its name before the product was renamed still compile", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "earlier-name-test-"));
  try {
    const source = await readFile(path.join(fixtures, "weather.tsx"), "utf8");
    assert.ok(source.includes('from "@uqlock/widgets"'));
    const earlier = path.join(dir, "weather.tsx");
    await writeFile(earlier, source.replaceAll('"@uqlock/widgets"', '"@northlight/widgets"'));
    const outcomes = await compileFile(earlier, root);
    assert.ok(outcomes.length > 0);
    for (const outcome of outcomes) {
      assert.equal(outcome.kind, "widget", JSON.stringify(outcome));
      const expected = JSON.parse(await readFile(path.join(fixtures, `${outcome.id}.json`), "utf8"));
      assert.deepEqual(outcome.file, expected, `widget ${outcome.id}`);
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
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

const layouts = path.join(root, "test", "layouts");

test("every layout fixture compiles to its hand-written layout", async () => {
  const names = await readdir(layouts);
  const produced = [];
  for (const source of names.filter((n) => n.endsWith(".tsx"))) {
    for (const outcome of await compileFile(path.join("test", "layouts", source), root)) {
      assert.equal(outcome.kind, "layout", `${source}: ${JSON.stringify(outcome)}`);
      // The browser's own layout is compared with the file the browser reads.
      const expected = outcome.id === "default"
        ? path.join(root, "..", "..", "crates", "theme", "layouts", "default.json")
        : path.join(layouts, `${outcome.id}.layout.json`);
      assert.deepEqual(outcome.file, JSON.parse(await readFile(expected, "utf8")), `${source}: layout ${outcome.id}`);
      if (outcome.id !== "default") produced.push(`${outcome.id}.layout.json`);
    }
  }
  assert.deepEqual(produced.sort(), names.filter((n) => n.endsWith(".json")).sort());
});

const layoutErrors = [
  ["html.tsx", 10, "<div> is not a layout component: a layout has no HTML or SVG"],
  ["widget-component.tsx", 10, "<Text> is not a layout component: a layout holds regions and the browser's pieces"],
  ["unknown-setting.tsx", 11, "settings.theme is not a setting a layout can read"],
  ["bad-value.tsx", 10, 'settings.address_bar cannot be "bottom"; it is one of "sidebar", "top"'],
  ["unknown-prop.tsx", 8, "<Sidebar> has no prop side"],
  ["size.tsx", 7, "<TopBar> takes height, a whole number of DIP"],
  ["hook.tsx", 7, "a layout runs no code: useState cannot be used in one"],
  ["leaf-children.tsx", 9, "<Page> takes no children"],
  ["bare-binding.tsx", 10, "<Show> when tests settings.address_bar with eq or ne and one of its values"],
  ["not-window.tsx", 6, "a layout starts with <Window>"],
];

for (const [file, line, message] of layoutErrors) {
  test(`layout ${file} is refused where it is written`, async () => {
    const outcomes = await compileFile(path.join("test", "layout-errors", file), root);
    assert.equal(outcomes.length, 1);
    const [outcome] = outcomes;
    assert.equal(outcome.kind, "errors", JSON.stringify(outcome));
    assert.equal(outcome.problems.length, 1, JSON.stringify(outcome.problems));
    const [problem] = outcome.problems;
    assert.ok(problem.message.startsWith(`layout broken: ${message}`), problem.message);
    assert.match(problem.at, new RegExp(`^test/layout-errors/${file.replace(".", "\\.")}:${line}:\\d+$`));
  });
}

test("the command line writes layouts next to widgets", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "layouts-test-"));
  try {
    const lines = [];
    const status = await main(["--out", out, path.join("test", "layouts", "dusk.tsx")], { cwd: root, log: (l) => lines.push(l) });
    assert.equal(status, 0, lines.join("\n"));
    const written = JSON.parse(await readFile(path.join(out, "dusk.layout.json"), "utf8"));
    assert.deepEqual(written, JSON.parse(await readFile(path.join(layouts, "dusk.layout.json"), "utf8")));
  } finally {
    await rm(out, { recursive: true, force: true });
  }
});

const logic = [
  ["hook.tsx", "counter", 8, "useState"],
  ["handler.tsx", "clicker", 9, "onPress on <Button>"],
];

for (const [file, id, line, what] of logic) {
  test(`${file} is a logic widget, not an error`, async () => {
    const outcomes = await compileFile(path.join("test", "logic", file), root);
    assert.deepEqual(
      outcomes.map((o) => ({ ...o, at: o.at?.replace(/:\d+$/, "") })),
      [{ kind: "logic", id, what, at: `test/logic/${file}:${line}`, file: outcomes[0].file }],
    );
    assert.equal(outcomes[0].file.id, id);
    assert.equal(outcomes[0].file.logic, true);
    assert.deepEqual(outcomes[0].file.layouts, {});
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
    assert.match(lines.at(-1), /^logic: test\/logic\/hook\.tsx:8:\d+: widget counter uses useState, .*pass --logic <module>$/);
    await assert.rejects(readFile(path.join(out, "counter.json"), "utf8"));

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

    // A logic module is bundled to the file given, the same text `bundleLogic` makes,
    // and only with both options.
    const logicOut = path.join(out, "plugin", "logic.js");
    assert.equal(await main(["--logic", fixture("plugin", "counter.tsx"), "--logic-out", logicOut], { cwd: root, log }), 0);
    assert.equal(await readFile(logicOut, "utf8"), await bundleLogic(fixture("plugin", "counter.tsx"), root));
    assert.equal(await main(["--logic", fixture("plugin", "counter.tsx")], { cwd: root, log }), 1);
    assert.match(lines.at(-1), /^usage: /);
    assert.equal(await main(["--logic", fixture("plugin", "missing.tsx"), "--logic-out", logicOut], { cwd: root, log }), 1);
    assert.match(lines.at(-1), /^error: .*missing\.tsx/);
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
    { kind: "errors", id: undefined, problems: [{ message: "the file exports no widget or layout", at: "test/broken/empty.tsx" }] },
  ]);
  // A module that throws while it is loaded.
  const throws = await compileFile(path.join("test", "broken", "throws.tsx"), root);
  assert.equal(throws[0].kind, "errors");
  assert.equal(throws[0].problems[0].message, "configuration missing");
  assert.match(throws[0].problems[0].at, /^test\/broken\/throws\.tsx:4:\d+$/);
});

test("with --logic the command line bundles the logic and writes the logic widgets' files", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "widgets-test-"));
  try {
    const lines = [];
    const log = (line) => lines.push(line);
    const counter = path.join("test", "logic", "hook.tsx");
    const module = path.join("test", "logic", "hook-logic.tsx");
    assert.equal(await main(["--out", out, "--logic", module, counter], { cwd: root, log }), 0);
    assert.deepEqual(lines, []);
    assert.equal(await readFile(path.join(out, "logic.js"), "utf8"), await bundleLogic(module, root));
    assert.match(await readFile(path.join(out, "logic.js"), "utf8"), /export \{[^}]*\bstart\b[^}]*\}/);
    const file = JSON.parse(await readFile(path.join(out, "counter.json"), "utf8"));
    assert.equal(file.id, "counter");
    assert.equal(file.logic, true);
    assert.deepEqual(file.layouts, {});

    // A module that does not build writes nothing.
    await rm(out, { recursive: true });
    const broken = path.join("test", "broken", "syntax.tsx");
    assert.equal(await main(["--out", out, "--logic", broken, counter], { cwd: root, log }), 1);
    assert.match(lines.at(-1), /^error: test\/broken\/syntax\.tsx:6:\d+: /);
    await assert.rejects(readdir(out));

    assert.equal(await main(["--out", out, counter, "--logic"], { cwd: root, log }), 1);
    assert.match(lines.at(-1), /^usage: /);
  } finally {
    await rm(out, { recursive: true, force: true });
  }
});

test("the demo plugin's built files are its current sources built", async () => {
  const out = await mkdtemp(path.join(tmpdir(), "widgets-test-"));
  try {
    const demo = path.resolve(root, "../../examples/plugins/demo-counter");
    const lines = [];
    const status = await main(
      ["--out", out, "--logic", path.join(demo, "src/logic.tsx"), path.join(demo, "src/widgets.tsx")],
      { cwd: root, log: (l) => lines.push(l) },
    );
    assert.equal(status, 0, lines.join("\n"));
    for (const name of ["logic.js", "counter.json"]) {
      assert.equal(
        await readFile(path.join(demo, "build", name), "utf8"),
        await readFile(path.join(out, name), "utf8"),
        `examples/plugins/demo-counter/build/${name} is stale: rebuild it (see src/widgets.tsx)`,
      );
    }
  } finally {
    await rm(out, { recursive: true, force: true });
  }
});
