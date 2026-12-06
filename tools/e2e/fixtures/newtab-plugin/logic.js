// The new tab fixture's logic, written against the host API directly (no SDK): it
// draws its new tab page whenever the browser places that copy, and throws on every
// batch of events, so that a check can make it fail until the browser disables it.
// Every reply and placement is logged ("plugin <id> log info: ..."), which the checks
// read.

let nextCall = 1;
const log = (text) => nl.log(1, text);

const text = (value, tone = "neutral", size = "body") => ({ kind: "text", text: value, tone, size });

function page() {
  return {
    kind: "stack",
    direction: "column",
    gap: "large",
    children: [
      text("Fixture start page", "accent"),
      // Markup in a plugin's text is text.
      text('<img src=x onerror="document.title=\'pwned\'">'),
      { kind: "link", url: "https://example.org/fixture-link", label: "Fixture link" },
      { kind: "progress", value: 2, max: 4, label: "Halfway", tone: "positive" },
      { kind: "sparkline", values: [3, 1, 4, 1, 5], tone: "accent" },
    ],
  };
}

function render(widget, key) {
  if (widget !== "page") return;
  const call = nextCall++;
  const code = nl.send(JSON.stringify({ call, request: { req: "widget_render", widget, instance_key: key, tree: page() } }));
  if (code !== 0) log(`send render ${key} refused by the host: ${code}`);
}

export function start(json) {
  const s = JSON.parse(json);
  for (const w of s.widgets) render(w.widget, w.instance_key);
  log(`started with ${s.widgets.length} copies`);
}

export function handle(json) {
  const d = JSON.parse(json);
  switch (d.d) {
    case "reply":
      log(`reply ${d.call}: ${"err" in d.result ? `error ${d.result.err.code}` : "ok"}`);
      break;
    case "widget":
      if (d.event.kind === "resized") render(d.widget, d.instance_key);
      log(`widget ${d.widget} ${d.event.kind}`);
      break;
    case "events":
      // On purpose: the browser counts this as a failure of the plugin.
      throw new Error("the fixture fails when it hears of a new tab");
    default:
      log(`unhandled ${d.d}`);
  }
}
