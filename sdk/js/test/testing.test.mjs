// Tests of the plugin test harness (`bin/testing.mjs`) on the counter fixture: what a
// plugin author's test sees when it starts the plugin, presses a control and refuses a
// request.

import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { loadPlugin } from "../bin/testing.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const COPY = { widget: "counter", instance_key: "K1", placement: "sidebar.top", size: "s" };
const press = (key) => ({ d: "component_action", widget: "counter", instance_key: "K1", key, value: "press", gesture: "AAAAAAAAAAAAAAAAAAAAAA" });

test("a started plugin renders each copy and a press sends a patch", async () => {
  const plugin = await loadPlugin("test/plugin/counter.tsx", { cwd: root });
  plugin.start({ widgets: [COPY] });
  const sent = plugin.take();
  const render = sent.find((s) => s.request.req === "widget_render");
  assert.ok(render, JSON.stringify(sent));
  assert.equal(render.request.instance_key, "K1");
  assert.deepEqual(render.request.tree.children[0], { kind: "text", text: "Pressed 0 times in s", tone: "neutral", size: "body" });
  for (const s of sent) plugin.deliver({ d: "reply", call: s.call, result: { ok: { res: "done" } } });
  plugin.deliver(press("add"));
  const [patch] = plugin.take();
  assert.equal(patch.request.req, "widget_patch");
  assert.ok(
    patch.request.patch.some((op) => op.path === "/children/0/text" && op.value === "Pressed 1 times in s"),
    JSON.stringify(patch.request.patch),
  );
});

test("a request the host refuses reaches the plugin as its refusal", async () => {
  const plugin = await loadPlugin("test/plugin/counter.tsx", { cwd: root });
  plugin.start({ widgets: [COPY] });
  for (const s of plugin.take()) plugin.deliver({ d: "reply", call: s.call, result: { ok: { res: "done" } } });
  plugin.refuse = 403;
  plugin.deliver(press("tell"));
  await new Promise((resolve) => setImmediate(resolve));
  plugin.refuse = 0;
  const shown = plugin.take().find((s) => s.request.req === "widget_patch");
  assert.ok(shown, "no patch after the refusal");
  assert.ok(JSON.stringify(shown.request.patch).includes("Refused: 403"), JSON.stringify(shown.request.patch));
});

test("a module that does not export what logic() returns is refused by name", async () => {
  await assert.rejects(loadPlugin("test/fixtures/weather.tsx", { cwd: root }), /weather\.tsx does not export start and handle/);
});
