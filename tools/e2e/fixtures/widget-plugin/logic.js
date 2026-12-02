// The widget fixture's logic, written against the host API directly (no SDK), so the
// end-to-end checks control every request: one logic widget whose controls count,
// send a patch the browser must refuse, open a modal and open a menu, and a line that
// follows the tabs.read grant. Every reply, modal closing and refused request is logged
// ("plugin <id> log info: ..."), which the checks read.

const copies = new Map(); // instance key -> { widget, size }
let granted = [];
let count = 0;
let tabs = 0;
let nextCall = 1;
const calls = new Map(); // call -> what it was

const log = (text) => nl.log(1, text);

function send(what, request) {
  const call = nextCall++;
  calls.set(call, what);
  const code = nl.send(JSON.stringify({ call, request }));
  if (code !== 0) log(`send ${what} refused by the host: ${code}`);
}

const text = (value, tone = "neutral") => ({ kind: "text", text: value, tone, size: "body" });
const button = (key, label) => ({ kind: "button", key, label, tone: "neutral" });
const tabsLine = () => (granted.includes("tabs.read") ? `Tabs: ${tabs}` : "No tabs.read");

function tree() {
  return {
    kind: "stack",
    direction: "column",
    gap: "small",
    children: [
      text(`Count: ${count}`),
      button("add", "Add"),
      button("bad", "Break"),
      button("ask", "Ask"),
      button("more", "More"),
      text(tabsLine()),
      { kind: "text_input", key: "name", placeholder: "Name", max: 40 },
      // Markup in a plugin's text is text.
      text('<b id="pwned">bold</b><img src=x>', "accent"),
    ],
  };
}

function render(key) {
  const copy = copies.get(key);
  send(`render ${key}`, { req: "widget_render", widget: copy.widget, instance_key: key, tree: tree() });
}

function patchAll(patch, what) {
  for (const [key, copy] of copies) {
    send(`${what} ${key}`, { req: "widget_patch", widget: copy.widget, instance_key: key, patch });
  }
}

export function start(json) {
  const s = JSON.parse(json);
  granted = s.granted;
  for (const w of s.widgets) {
    copies.set(w.instance_key, { widget: w.widget, size: w.size });
    render(w.instance_key);
  }
  log(`started with ${s.widgets.length} copies, reason ${JSON.stringify(s.reason)}`);
}

export function handle(json) {
  const d = JSON.parse(json);
  switch (d.d) {
    case "reply": {
      const what = calls.get(d.call);
      calls.delete(d.call);
      if ("err" in d.result) log(`reply ${what}: error ${d.result.err.code}`);
      else log(`reply ${what}: ok`);
      break;
    }
    case "widget": {
      const event = d.event;
      if (event.kind === "resized") {
        copies.set(d.instance_key, { widget: d.widget, size: event.size });
        render(d.instance_key);
      } else if (event.kind === "removed") {
        copies.delete(d.instance_key);
      }
      log(`widget ${d.instance_key} ${event.kind}`);
      break;
    }
    case "component_action":
      action(d);
      break;
    case "grants_changed":
      granted = d.granted;
      patchAll([{ op: "replace", path: "/children/5/text", value: tabsLine() }], "grants");
      log(`grants ${granted.join(",")}`);
      break;
    case "events":
      for (const e of d.events) if (e.kind === "tab.created") tabs++;
      send(`ack ${d.batch}`, { req: "ack", batch: d.batch });
      patchAll([{ op: "replace", path: "/children/5/text", value: tabsLine() }], "tabs");
      break;
    case "modal_closed":
      log(`modal ${d.modal} closed: ${d.reason}`);
      break;
    default:
      log(`unhandled ${d.d}`);
  }
}

function action(d) {
  log(`action ${d.modal === undefined ? `widget ${d.instance_key}` : `modal ${d.modal}`} key ${d.key}`);
  if (d.key === "name") log(`value ${JSON.stringify(d.value)}`);
  if (d.modal !== undefined) return;
  switch (d.key) {
    case "add":
      count++;
      patchAll([{ op: "replace", path: "/children/0/text", value: `Count: ${count}` }], "count");
      break;
    case "bad":
      // A right-to-left override in text: the browser refuses the patch and keeps the
      // last tree.
      patchAll([{ op: "replace", path: "/children/0/text", value: "‮evil" }], "bidi");
      break;
    case "ask":
      send("modal", {
        req: "modal_open",
        modal: "confirm",
        size: "small",
        gesture: d.gesture,
        tree: { kind: "stack", direction: "column", gap: "small", children: [text("Really?"), button("ok", "OK")] },
      });
      break;
    case "more":
      send("menu", {
        req: "menu_open",
        anchor: { widget: d.widget, instance_key: d.instance_key, key: "more" },
        items: [{ key: "reset", title: "Reset" }],
        gesture: d.gesture,
      });
      break;
    case "reset":
      count = 0;
      patchAll([{ op: "replace", path: "/children/0/text", value: "Count: 0" }], "reset");
      break;
  }
}
