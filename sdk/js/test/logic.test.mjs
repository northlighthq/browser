// Tests of the logic runtime: keyed patches applied by a test applier written from
// RFC 6902, and the runtime driven through `start` and `handle` with a test host, as
// the JavaScript plugin host drives it. The host's own test runs the bundled fixture
// in the real engine (`cargo test -p host --test js widget_`).

import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { bundleLogic } from "../bin/build.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const fixture = path.join(root, "..", "..", "crates", "host", "tests", "fixtures", "counter.js");

/** Imports a bundle of `file` as a fresh module. */
async function load(file) {
  const dir = await mkdtemp(path.join(tmpdir(), "logic-"));
  try {
    const out = path.join(dir, "bundle.mjs");
    await writeFile(out, await bundleLogic(file, root));
    return await import(pathToFileURL(out).href);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

const cases = await load("test/plugin/cases.tsx");

// RFC 6902, the operations the runtime sends, applied to a copy.
function apply(doc, patch) {
  let result = structuredClone(doc);
  const parse = (pointer) =>
    pointer === "" ? [] : pointer.slice(1).split("/").map((t) => t.replaceAll("~1", "/").replaceAll("~0", "~"));
  const parent = (tokens) => tokens.slice(0, -1).reduce((node, t) => node[Array.isArray(node) ? Number(t) : t], result);
  const take = (tokens) => {
    const p = parent(tokens);
    const last = tokens.at(-1);
    if (Array.isArray(p)) {
      return p.splice(Number(last), 1)[0];
    }
    const value = p[last];
    delete p[last];
    return value;
  };
  const put = (tokens, value, insert) => {
    if (tokens.length === 0) {
      result = value;
      return;
    }
    const p = parent(tokens);
    const last = tokens.at(-1);
    if (Array.isArray(p)) {
      const i = last === "-" ? p.length : Number(last);
      assert.ok(i >= 0 && i <= p.length - (insert ? 0 : 1), `index ${last} out of range`);
      p.splice(i, insert ? 0 : 1, value);
    } else {
      assert.ok(insert || last in p, `replace of missing ${last}`);
      p[last] = value;
    }
  };
  for (const op of patch) {
    if (op.op === "add") {
      put(parse(op.path), structuredClone(op.value), true);
    } else if (op.op === "replace") {
      put(parse(op.path), structuredClone(op.value), false);
    } else if (op.op === "remove") {
      take(parse(op.path));
    } else if (op.op === "move") {
      put(parse(op.path), take(parse(op.from)), true);
    } else {
      assert.fail(`unknown op ${op.op}`);
    }
  }
  return result;
}

const text = (t) => ({ kind: "text", text: t, tone: "neutral", size: "body" });
const row = (key, t) => ({ kind: "list_item", key, children: [text(t)] });
const list = (...rows) => ({ kind: "stack", direction: "column", gap: "small", children: [text("head"), { kind: "list", items: rows }] });

const pairs = [
  ["a text changes", text("a"), text("b")],
  ["a node changes kind", text("a"), { kind: "divider" }],
  ["a field appears and goes", { kind: "progress", value: 1, max: 2, tone: "accent", label: "x" }, { kind: "progress", value: 1, max: 2, tone: "accent" }],
  [
    "a when flips to its else",
    { kind: "when", test: { bind: "/data/a", op: "exists" }, then: text("yes") },
    { kind: "when", test: { bind: "/data/a", op: "exists" }, then: text("yes"), else: text("no") },
  ],
  ["a row is inserted", list(row("a", "A"), row("c", "C")), list(row("a", "A"), row("b", "B"), row("c", "C"))],
  ["a row is removed", list(row("a", "A"), row("b", "B"), row("c", "C")), list(row("a", "A"), row("c", "C"))],
  ["rows are reordered and changed", list(row("a", "A"), row("b", "B"), row("c", "C")), list(row("c", "C2"), row("a", "A"), row("b", "B"))],
  ["rows are replaced", list(row("a", "A"), row("b", "B")), list(row("x", "X"), row("b", "B"), row("y", "Y"))],
  ["the list empties and fills", list(), list(row("a", "A"))],
  ["children grow and shrink", list(row("a", "A")), { ...list(row("a", "A")), children: [text("head")] }],
];

for (const [name, before, after] of pairs) {
  test(`a patch turns one tree into the other: ${name}`, () => {
    const patch = cases.diff(before, after);
    assert.deepEqual(apply(before, patch), after, JSON.stringify(patch));
    assert.deepEqual(cases.diff(after, after), []);
  });
}

test("keyed rows move as single operations", () => {
  const patch = cases.diff(list(row("a", "A"), row("b", "B"), row("c", "C")), list(row("c", "C"), row("a", "A"), row("b", "B")));
  assert.deepEqual(patch, [{ op: "move", from: "/children/1/items/2", path: "/children/1/items/0" }]);
  const inserted = cases.diff(list(row("a", "A")), list(row("b", "B"), row("a", "A")));
  assert.deepEqual(inserted, [{ op: "add", path: "/children/1/items/0", value: row("b", "B") }]);
});

/** A host that records what the runtime sends and logs, and answers `send` with `code`. */
function host(code = 0) {
  const h = {
    sent: [],
    logs: [],
    code,
    send(json, body) {
      h.sent.push({ ...JSON.parse(json), body });
      return h.code;
    },
    log(level, line) {
      h.logs.push(`${level} ${line}`);
    },
    take() {
      return h.sent.splice(0);
    },
  };
  return h;
}

const START = { api: 1, granted: [], config: {}, theme: "light", reduced_motion: false, locale: "en", reason: "event" };

function started(names, { config = {}, copies = [["K1"]] } = {}) {
  const h = host();
  const plugin = cases.make(names, h);
  const widgets = [];
  for (const name of names) {
    for (const [key] of copies) {
      widgets.push({ widget: name, instance_key: key, placement: "sidebar.top", size: "s" });
    }
  }
  plugin.start(JSON.stringify({ ...START, config, widgets }));
  return { h, plugin };
}

const deliver = (plugin, delivery, data) => plugin.handle(JSON.stringify(delivery), data);
const GESTURE = "AAAAAAAAAAAAAAAAAAAAAA";
const press = (widget, key, value = "press", instance_key = "K1") => ({
  d: "component_action",
  widget,
  instance_key,
  key,
  value,
  gesture: GESTURE,
});
const done = (call) => ({ d: "reply", call, result: { ok: { res: "done" } } });
const settle = () => new Promise((resolve) => setImmediate(resolve));

test("the first tree is rendered whole, a change is a patch, no change sends nothing", async () => {
  const { h, plugin } = started(["controls"]);
  const [render] = h.take();
  assert.equal(render.request.req, "widget_render");
  assert.equal(render.request.widget, "controls");
  assert.equal(render.request.instance_key, "K1");
  const toggle = render.request.tree.children[0];
  assert.deepEqual(toggle, { kind: "toggle", key: "on", label: "On", note: "", on: false, enabled: true });
  assert.deepEqual(render.request.tree.children[2], { kind: "text_input", key: "q", placeholder: "", max: 20 });
  deliver(plugin, done(render.call));
  deliver(plugin, press("controls", "on", { toggle: true }));
  const [patch] = h.take();
  assert.equal(patch.request.req, "widget_patch");
  assert.deepEqual(patch.request.patch, [{ op: "replace", path: "/children/0/on", value: true }]);
  deliver(plugin, press("controls", "on", { toggle: true }));
  assert.deepEqual(h.take(), []);
});

test("each control's value reaches its handlers", async () => {
  const { h, plugin } = started(["controls"]);
  h.take();
  deliver(plugin, press("controls", "pick", { select: "b" }));
  deliver(plugin, press("controls", "q", { text: "hello" }));
  deliver(plugin, press("controls", "pick", "press"));
  deliver(plugin, press("controls", "nothing"));
  deliver(plugin, press("controls", "fail"));
  await settle();
  assert.deepEqual(h.logs, [
    "1 picked b",
    "1 changed hello",
    "1 submitted hello",
    "2 action pick of widget controls sent a value its <Select> does not send",
    "2 action nothing of widget controls, which shows no such control",
    "3 onPress of fail in widget controls: Error: handler failed",
  ]);
});

test("an action without a copy is refused when several copies are placed", () => {
  const { h, plugin } = started(["controls"], { copies: [["K1"], ["K2"]] });
  assert.equal(h.take().length, 2);
  const { instance_key: _, ...action } = press("controls", "on", { toggle: true });
  deliver(plugin, action);
  assert.deepEqual(h.logs, ["3 action on of widget controls names no copy, and 2 are placed"]);
  deliver(plugin, press("controls", "on", { toggle: true }, "K2"));
  const [patch] = h.take();
  assert.equal(patch.request.instance_key, "K2");
});

test("effects run after the tree is sent and again only when their deps change", () => {
  const { h, plugin } = started(["effects"]);
  assert.deepEqual(h.logs, ["1 effect 0"]);
  assert.equal(h.take().length, 1);
  deliver(plugin, press("effects", "other", "press", "K1"));
  assert.deepEqual(h.logs, ["1 effect 0"]);
  deliver(plugin, press("effects", "count", "press", "K1"));
  assert.deepEqual(h.logs, ["1 effect 0", "1 cleanup 0", "1 effect 1"]);
  deliver(plugin, { d: "widget", widget: "effects", instance_key: "K1", event: { kind: "removed" } });
  assert.deepEqual(h.logs.at(-1), "1 cleanup 1");
});

test("data, configuration and intervals follow their deliveries", () => {
  const { h, plugin } = started(["sources"], { config: { city: "Oslo" } });
  const [render, timer] = h.take();
  assert.equal(render.request.tree.text, "Oslo: none / none");
  assert.deepEqual(timer.request, { req: "timer_set", timer: "t1", after_ms: 2000, every_ms: 2000 });
  deliver(plugin, { d: "data", source: "weather", status: 200, body: { temp: 7 } });
  assert.deepEqual(h.take()[0].request.patch, [{ op: "replace", path: "/text", value: "Oslo: 7 / 7" }]);
  deliver(plugin, { d: "data", source: "weather", status: 503, body: null });
  assert.deepEqual(h.take(), []);
  deliver(plugin, { d: "config_changed", config: { city: "Lima" } });
  assert.deepEqual(h.take()[0].request.patch, [{ op: "replace", path: "/text", value: "Lima: 7 / 7" }]);
  deliver(plugin, { d: "timer", timer: "t1" });
  deliver(plugin, { d: "widget", widget: "sources", instance_key: "K1", event: { kind: "hidden" } });
  assert.deepEqual(h.take()[0].request, { req: "timer_clear", timer: "t1" });
  deliver(plugin, { d: "timer", timer: "t1" });
  deliver(plugin, { d: "widget", widget: "sources", instance_key: "K1", event: { kind: "shown" } });
  assert.deepEqual(h.take()[0].request, timer.request);
  deliver(plugin, { d: "widget", widget: "sources", instance_key: "K1", event: { kind: "removed" } });
  assert.deepEqual(h.take()[0].request, { req: "timer_clear", timer: "t1" });
  assert.deepEqual(h.logs, ["2 data source weather answered 503; its last data stays", "1 tick"]);
});

test("a copy is rendered at its new size, and a copy placed later once its size arrives", () => {
  const { h, plugin } = started(["sources"], { copies: [] });
  assert.deepEqual(h.take(), []);
  deliver(plugin, { d: "widget", widget: "sources", instance_key: "K9", event: { kind: "placed" } });
  assert.deepEqual(h.take(), []);
  deliver(plugin, { d: "widget", widget: "sources", instance_key: "K9", event: { kind: "resized", size: "m" } });
  assert.deepEqual(
    h.take().map((s) => s.request.req),
    ["widget_render", "timer_set"],
  );
});

test("a refused render is logged and the next update is sent whole", async () => {
  const { h, plugin } = started(["controls"]);
  const [render] = h.take();
  deliver(plugin, { d: "reply", call: render.call, result: { err: { code: 400, detail: "invalid tree" } } });
  await settle();
  assert.deepEqual(h.logs, ["3 widget_render of widget controls copy K1: RequestError: 400: invalid tree"]);
  deliver(plugin, press("controls", "on", { toggle: true }));
  assert.equal(h.take()[0].request.req, "widget_render");
});

test("a request the host refuses at once rejects with its code", async () => {
  const { h, plugin } = started(["controls"]);
  h.take();
  h.code = 429;
  deliver(plugin, press("controls", "on", { toggle: true }));
  await settle();
  assert.deepEqual(h.logs, ["3 widget_patch of widget controls copy K1: RequestError: 429: too many calls are outstanding"]);
});

test("a command runs its handler with its context and gesture, and an unknown one is logged", () => {
  const { h, plugin } = started(["controls"]);
  h.take();
  const seen = [];
  cases.onCommand("save-link", (context, gesture) => seen.push([context, gesture]));
  deliver(plugin, { d: "command", command: "save-link", context: { "link.url": "https://example.org/" }, gesture: GESTURE });
  assert.deepEqual(seen, [[{ "link.url": "https://example.org/" }, GESTURE]]);
  deliver(plugin, { d: "command", command: "other", context: {}, gesture: GESTURE });
  assert.deepEqual(h.logs, ["2 no handler for command other: call onCommand for it"]);
});

test("keyword input reaches its handler, and suggest answers that input", async () => {
  const { h, plugin } = started(["controls"]);
  h.take();
  deliver(plugin, { d: "omnibox_input", input: 7, text: "before a handler" });
  assert.deepEqual(h.logs, ["2 the address bar sent keyword input: call onOmniboxInput for it"]);
  const seen = [];
  cases.onOmniboxInput((input) => {
    seen.push(input);
    cases.suggest(input.input, [{ title: `Find ${input.text}`, key: "find" }]);
  });
  deliver(plugin, { d: "omnibox_input", input: 8, text: "otters" });
  assert.deepEqual(seen, [{ input: 8, text: "otters" }]);
  const [sent] = h.take();
  assert.deepEqual(sent.request, { req: "omnibox_suggestions", input: 8, rows: [{ title: "Find otters", key: "find" }] });
});

test("hooks called in another order fail the render", () => {
  const { h, plugin } = started(["unordered"]);
  h.take();
  assert.throws(() => deliver(plugin, press("unordered", "more")), /widget unordered called its hooks in another order/);
});

const mistakes = [
  ["key", 'key "Add" of <Button>: a key is 1 to 64 characters'],
  ["no-key", "<Button> needs a key, a string"],
  ["show", "<Show> when takes a boolean in a logic widget"],
  ["interval", "RangeError: useInterval takes whole milliseconds, at least 1000; got 999"],
];

for (const [mistake, message] of mistakes) {
  test(`a logic widget's mistake fails the render before anything is sent: ${mistake}`, () => {
    const h = host();
    const plugin = cases.make(["mistakes"], h);
    const widgets = [{ widget: "mistakes", instance_key: "K1", placement: "sidebar.top", size: "s" }];
    assert.throws(
      () => plugin.start(JSON.stringify({ ...START, config: { mistake }, widgets })),
      (error) => error.name === "BuildError" && error.message.includes(message),
    );
    assert.deepEqual(h.sent, []);
  });
}

test("useStorage reads its key once, renders the stored value and keeps what is set", async () => {
  const { h, plugin } = started(["stored"]);
  const sent = h.take();
  const get = sent.find((m) => m.request.req === "storage_get");
  const render = sent.find((m) => m.request.req === "widget_render");
  assert.deepEqual(get.request, { req: "storage_get", key: "count" });
  assert.equal(render.request.tree.children[0].text, "none");
  deliver(plugin, done(render.call));
  deliver(plugin, { d: "reply", call: get.call, result: { ok: { res: "value", value: 4 } } });
  await settle();
  const [patch] = h.take();
  assert.equal(patch.request.req, "widget_patch");
  assert.deepEqual(patch.request.patch, [{ op: "replace", path: "/children/0/text", value: "4" }]);
  deliver(plugin, done(patch.call));
  deliver(plugin, press("stored", "more"));
  await settle();
  const next = h.take();
  const set = next.find((m) => m.request.req === "storage_set");
  assert.deepEqual(set.request, { req: "storage_set", key: "count", value: 5 });
  const shown = next.find((m) => m.request.req === "widget_patch");
  assert.deepEqual(shown.request.patch, [{ op: "replace", path: "/children/0/text", value: "5" }]);
});

test("storage.get answers undefined for a key that holds nothing and rejects other refusals", async () => {
  const { h, plugin } = started(["controls"]);
  h.take();
  const missing = cases.storage.get("nothing");
  const [first] = h.take();
  deliver(plugin, { d: "reply", call: first.call, result: { err: { code: 404, detail: "nothing is stored" } } });
  assert.equal(await missing, undefined);
  const locked = cases.storage.get("sealed");
  const [second] = h.take();
  deliver(plugin, { d: "reply", call: second.call, result: { err: { code: 423, detail: "locked" } } });
  await assert.rejects(locked, { name: "RequestError", code: 423 });
});

test("hooks outside the logic runtime still mark a logic widget", () => {
  assert.throws(() => cases.useState(0), { name: "NeedsLogic" });
});

test("the host's fixture is the current bundle of test/plugin/counter.tsx", async () => {
  // Regenerate with:
  // node -e 'import("./bin/build.mjs").then(async (b) => process.stdout.write(await b.bundleLogic("test/plugin/counter.tsx")))' > ../../crates/host/tests/fixtures/counter.js
  const bundle = await bundleLogic("test/plugin/counter.tsx", root);
  assert.equal(await readFile(fixture, "utf8"), bundle);
  // Nothing of the web or Node, which the host does not have.
  for (const name of ["console", "setTimeout", "queueMicrotask", "structuredClone", "WeakRef", "process", "require("]) {
    assert.ok(!bundle.includes(name), `the bundle uses ${name}`);
  }
});

test("events reach their handlers and each batch is acknowledged after them", () => {
  const { h, plugin } = started(["iface"]);
  h.take();
  deliver(plugin, { d: "grants_changed", granted: ["tabs.read"] });
  const [granted] = h.take();
  assert.deepEqual(granted.request.patch, [{ op: "replace", path: "/children/0/text", value: "tabs 0" }]);
  const tab = (id) => ({ kind: "tab.created", tab: id, workspace: 1, location: {} });
  deliver(plugin, { d: "events", batch: 7, events: [tab(1), tab(2)] });
  const sent = h.take();
  assert.deepEqual(
    sent.map((s) => s.request.req),
    ["ack", "widget_patch"],
  );
  assert.equal(sent[0].request.batch, 7);
  assert.deepEqual(sent[1].request.patch, [{ op: "replace", path: "/children/0/text", value: "tabs 2" }]);
  deliver(plugin, { d: "grants_changed", granted: [] });
  assert.deepEqual(h.take()[0].request.patch, [{ op: "replace", path: "/children/0/text", value: "no tabs.read" }]);
});

test("a control's use carries its gesture to a modal, whose controls and closing reach the plugin", () => {
  const { h, plugin } = started(["iface"]);
  h.take();
  deliver(plugin, press("iface", "ask"));
  const [open] = h.take();
  assert.equal(open.request.req, "modal_open");
  assert.equal(open.request.modal, "m");
  assert.equal(open.request.gesture, GESTURE);
  assert.equal(open.request.size, "small");
  assert.deepEqual(open.request.tree, { kind: "button", key: "yes", label: "Yes", tone: "neutral" });
  const other = "BBBBBBBBBBBBBBBBBBBBBB";
  deliver(plugin, { d: "component_action", modal: "m", key: "yes", value: "press", gesture: other });
  deliver(plugin, { d: "component_action", modal: "m", key: "no", value: "press", gesture: other });
  deliver(plugin, { d: "modal_closed", modal: "m", reason: "dismissed" });
  deliver(plugin, { d: "component_action", modal: "m", key: "yes", value: "press", gesture: other });
  assert.deepEqual(h.logs, [
    `1 yes ${other}`,
    "2 action no of modal m, which shows no such control",
    "1 closed dismissed",
    "2 action yes of modal m, which shows no such control",
  ]);
});

test("a menu opens at the copy's control and its choice runs once", () => {
  const { h, plugin } = started(["iface"]);
  h.take();
  deliver(plugin, { d: "grants_changed", granted: ["tabs.read"] });
  deliver(plugin, { d: "events", batch: 1, events: [{ kind: "tab.created", tab: 1, workspace: 1, location: {} }] });
  h.take();
  deliver(plugin, press("iface", "more"));
  const [menu] = h.take();
  assert.equal(menu.request.req, "menu_open");
  assert.deepEqual(menu.request.anchor, { widget: "iface", instance_key: "K1", key: "more" });
  assert.deepEqual(menu.request.items, [{ key: "reset", title: "Reset" }]);
  assert.equal(menu.request.gesture, GESTURE);
  deliver(plugin, press("iface", "reset"));
  assert.deepEqual(h.take()[0].request.patch, [{ op: "replace", path: "/children/0/text", value: "tabs 0" }]);
  deliver(plugin, press("iface", "reset"));
  assert.deepEqual(h.logs, ["2 action reset of widget iface, which shows no such control"]);
});
