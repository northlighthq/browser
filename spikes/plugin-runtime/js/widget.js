// A widget with JavaScript logic, as a package would carry it after the JSX transform
// (`jsxFactory: h`): the status widget of `guests/tpl-widget`, written with hooks.
// The first part stands in for a small SDK runtime bundled with the widget.

// ---- SDK runtime (hooks, h, delivery dispatch) ----
const hooks = [];
let hookIndex = 0;
let dirty = false;
let callId = 0;
const handlers = new Map();
const sources = new Map();

function useState(initial) {
  const i = hookIndex++;
  if (hooks.length <= i) hooks.push(initial);
  const set = (value) => {
    const next = typeof value === "function" ? value(hooks[i]) : value;
    if (next !== hooks[i]) {
      hooks[i] = next;
      dirty = true;
    }
  };
  return [hooks[i], set];
}

function useSource(name) {
  return sources.get(name);
}

function flat(children, out) {
  for (const c of children) {
    if (Array.isArray(c)) flat(c, out);
    else if (c !== null && c !== undefined && c !== false) out.push(c);
  }
  return out;
}

// Builds component nodes of `docs/plugins/components.md`; event handler props are kept
// in the runtime by key and never leave the instance.
function h(kind, props, ...children) {
  props = props || {};
  if (typeof kind === "function") return kind({ ...props, children });
  const kids = flat(children, []);
  if (kind === "item") return { key: props.key, children: kids };
  const node = { kind };
  for (const k in props) {
    const v = props[k];
    if (typeof v === "function") handlers.set(props.key, v);
    else node[k] = v;
  }
  if (kind === "stack") node.children = kids;
  if (kind === "list") node.items = kids;
  return node;
}

function render(root, widget) {
  handlers.clear();
  hookIndex = 0;
  dirty = false;
  const tree = h(root, null);
  callId += 1;
  return JSON.stringify({ call: callId, request: { req: "widget_render", widget, tree } });
}

function mount(root, widget) {
  globalThis.__nl_handle = (json) => {
    const d = JSON.parse(json);
    if (d.d === "data") {
      sources.set(d.source, d.body);
      dirty = true;
    } else if (d.d === "component_action") {
      const handler = handlers.get(d.key);
      if (handler) handler(d.value);
    }
    return dirty ? render(root, widget) : null;
  };
}

// ---- The widget ----
function tone(item) {
  if (!item.ok) return "danger";
  return item.ms > 500 ? "warning" : "positive";
}

function Row({ item, selected, details, onSelect }) {
  const detail = details
    ? `${item.ms} ms, uptime ${item.up} %, region ${item.region}, checked by the status source every five minutes`
    : `${item.ms} ms, uptime ${item.up} %, measured from three probes over the last five minutes`;
  return h("item", { key: `svc-${item.id}` },
    h("stack", { direction: "row", gap: "small" },
      h("text", { text: `${item.name} in ${item.region}, monitored service`, tone: selected ? "accent" : "neutral", size: "body" }),
      h("text", { text: detail, tone: "neutral", size: "small" }),
      h("badge", { text: item.ok ? "up" : "down", tone: tone(item) }),
      h("meter", { label: "Latency", value: Math.min(item.ms, 1000), max: 1000, tone: tone(item), tags: [item.region, `tier-${(item.id % 3) + 1}`] }),
      h("button", { key: `sel-${item.id}`, label: selected ? "Selected" : "Select", tone: selected ? "accent" : "neutral", onPress: onSelect })));
}

function StatusWidget() {
  const data = useSource("status");
  const [selected, setSelected] = useState(null);
  const [details, setDetails] = useState(false);
  const [clicks, setClicks] = useState(0);
  const items = data ? data.items : [];
  const up = items.filter((i) => i.ok).length;
  return h("stack", { direction: "column", gap: "medium" },
    h("stack", { direction: "row", gap: "small" },
      h("text", { text: "Service status", tone: "neutral", size: "body" }),
      h("badge", { text: `${up} up`, tone: up === items.length ? "positive" : "warning" }),
      h("toggle", { key: "details", label: "Details", note: "Show the full check", on: details, enabled: true,
        onToggle: () => { setDetails((d) => !d); setClicks((c) => c + 1); } })),
    h("divider", null),
    h("list", null, items.map((item) => h(Row, {
      item, details, selected: selected === item.id,
      onSelect: () => { setSelected((s) => (s === item.id ? null : item.id)); setClicks((c) => c + 1); },
    }))),
    h("text", { text: `${items.length} services, ${clicks} clicks`, tone: "neutral", size: "small" }));
}

mount(StatusWidget, "status");
