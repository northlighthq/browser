// src/core.ts
var ELEMENT = /* @__PURE__ */ Symbol("element");
var COMPONENT = /* @__PURE__ */ Symbol("component");
var FORMATTED = /* @__PURE__ */ Symbol("formatted");
var CONDITION = /* @__PURE__ */ Symbol("condition");
function createElement(type, props, key, source) {
  return { [ELEMENT]: true, type, props: props ?? {}, key, source };
}
function isElement(value) {
  return typeof value === "object" && value !== null && ELEMENT in value;
}
function Fragment(props) {
  return props.children;
}
var states = /* @__PURE__ */ new WeakMap();
function bindingOf(value) {
  if ((typeof value === "function" || typeof value === "object") && value !== null) {
    return states.get(value);
  }
  return void 0;
}
function describe(state) {
  let text = state.root;
  for (const token3 of state.path) {
    text += /^(0|[1-9][0-9]*)$/.test(token3) ? `[${token3}]` : `.${token3}`;
  }
  return text;
}
var BuildError = class extends Error {
  source;
  constructor(message, source) {
    super(message);
    this.name = "BuildError";
    this.source = source;
  }
};
var NeedsLogic = class extends Error {
  what;
  source;
  constructor(what, source) {
    super(`${what} needs logic`);
    this.name = "NeedsLogic";
    this.what = what;
    this.source = source;
  }
};
function misuse(state, what, hint) {
  throw new BuildError(
    `${describe(state)} is a binding, filled in by the browser: a static widget cannot ${what} it; ${hint}`
  );
}
function makeBinding(state) {
  const proxy = new Proxy(function binding() {
  }, {
    get(_target, field) {
      if (field === Symbol.toPrimitive) {
        return () => misuse(
          state,
          "compute with",
          "arithmetic, comparisons and string building need the value. Put bindings in text as children, format them with format(), and test them with <Show when={...}> and eq, ne, lt, gt"
        );
      }
      if (field === Symbol.iterator) {
        return () => misuse(state, "iterate over", "repeat with <For each={...}>");
      }
      if (typeof field === "symbol") {
        return void 0;
      }
      return makeBinding({ ...state, path: [...state.path, field] });
    },
    apply() {
      return misuse(
        state,
        "call",
        "method calls need the value. Repeat a list with <For each={...}>, format a value with format()"
      );
    },
    construct() {
      return misuse(state, "construct", "use it as a prop or a child");
    },
    set() {
      return misuse(state, "change", "bindings are read-only");
    },
    defineProperty() {
      return misuse(state, "change", "bindings are read-only");
    },
    deleteProperty() {
      return misuse(state, "change", "bindings are read-only");
    },
    has() {
      return misuse(state, "test", "test it with <Show when={...}>");
    },
    ownKeys() {
      return misuse(state, "list the fields of", "bind each field you show");
    }
  });
  states.set(proxy, state);
  return proxy;
}
function formattedOf(value) {
  return typeof value === "object" && value !== null && FORMATTED in value ? value : void 0;
}
function conditionOf(value) {
  return typeof value === "object" && value !== null && CONDITION in value ? value : void 0;
}
var hooks;
function withHooks(current, render) {
  const outer = hooks;
  hooks = current;
  try {
    return render();
  } finally {
    hooks = outer;
  }
}
function active(name) {
  if (hooks === void 0) {
    throw new NeedsLogic(name);
  }
  return hooks;
}
function useState(initial) {
  return active("useState").useState(initial);
}
function useStorage(key) {
  return active("useStorage").useStorage(key);
}
function useInterval(callback, ms) {
  active("useInterval").useInterval(callback, ms);
}
function useEvent(kind, handler) {
  active("useEvent").useEvent(kind, handler);
}
function useGrants() {
  return active("useGrants").useGrants();
}
function useMenu() {
  return active("useMenu").useMenu();
}

// src/components.ts
function component(name) {
  const marker = () => {
    throw new Error(`<${name}> is a component: write it in JSX`);
  };
  Object.defineProperty(marker, COMPONENT, { value: name });
  return marker;
}
function componentName(type) {
  return typeof type === "function" && COMPONENT in type ? type[COMPONENT] : void 0;
}
var Stack = component("Stack");
var Grid = component("Grid");
var Divider = component("Divider");
var Spacer = component("Spacer");
var Text = component("Text");
var Icon = component("Icon");
var Image = component("Image");
var Badge = component("Badge");
var Progress = component("Progress");
var Meter = component("Meter");
var Sparkline = component("Sparkline");
var Chart = component("Chart");
var Num = component("Num");
var Time = component("Time");
var Link = component("Link");
var List = component("List");
var ListItem = component("ListItem");
var Toggle = component("Toggle");
var Button = component("Button");
var Select = component("Select");
var TextInput = component("TextInput");
var Show = component("Show");
var Switch = component("Switch");
var Match = component(
  "Match"
);
function For() {
  throw new Error("<For> is a component: write it in JSX");
}
Object.defineProperty(For, COMPONENT, { value: "For" });

// src/widget.ts
var WIDGET = /* @__PURE__ */ Symbol("widget");
function isWidget(value) {
  return typeof value === "object" && value !== null && WIDGET in value;
}
function widget(definition, render) {
  return {
    [WIDGET]: true,
    definition,
    render,
    stack: new Error().stack
  };
}

// src/layout.ts
var Window = component("Window");
var TopBar = component("TopBar");
var Sidebar = component("Sidebar");
var Row = component("Row");
var Column = component("Column");
var Page = component("Page");
var Dock = component("Dock");
var TabList = component("TabList");
var Omnibox = component("Omnibox");
var NavButtons = component("NavButtons");
var Workspaces = component("Workspaces");
var Footer = component("Footer");
var Downloads = component("Downloads");
var Spacer2 = component("Spacer");
var Placement = component("Placement");

// src/wire.ts
var TONES = ["neutral", "accent", "positive", "warning", "danger"];
var TEXT_SIZES = ["small", "body"];
var DIRECTIONS = ["row", "column"];
var GAPS = ["none", "small", "medium", "large"];
var IMAGE_FITS = ["contain", "cover"];
var CHART_KINDS = ["bar", "line"];
var ICON_NAMES = [
  "book",
  "box",
  "briefcase",
  "check",
  "chevron_down",
  "chevron_right",
  "chevron_up",
  "close",
  "code",
  "copy",
  "download",
  "edit",
  "eye",
  "file",
  "folder",
  "folder_open",
  "gear",
  "globe",
  "heart",
  "home",
  "keyboard",
  "layers",
  "link",
  "moon",
  "more",
  "muted",
  "pin",
  "plus",
  "search",
  "sparkle",
  "speaker",
  "star",
  "sun",
  "trash",
  "user"
];
var NUMBER_FORMAT = /^(integer|percent|bytes|decimal:[0-6])$/;
var TIME_FORMAT = /^(relative|clock|date)$/;

// src/compile.ts
var PROPS = {
  Stack: ["direction", "gap"],
  Grid: ["columns"],
  Divider: [],
  Spacer: ["size"],
  Text: ["tone", "size"],
  Icon: ["name", "asset", "tone"],
  Image: ["asset", "data", "fit", "max_px"],
  Badge: ["tone"],
  Progress: ["value", "max", "label", "tone"],
  Meter: ["label", "value", "max", "tone", "tags"],
  Sparkline: ["values", "tone"],
  Chart: ["chart", "series", "labels"],
  Num: ["value", "format"],
  Time: ["value", "format"],
  Link: ["url"],
  List: [],
  ListItem: [],
  Toggle: ["label", "note", "on", "enabled", "onChange"],
  Button: ["tone", "action", "onPress"],
  Select: ["options", "value", "onChange"],
  TextInput: ["placeholder", "max", "onChange", "onSubmit"],
  Show: ["when", "fallback"],
  Switch: ["fallback"],
  Match: ["when"],
  For: ["each", "max"]
};
var HANDLERS = {
  Toggle: ["onChange"],
  Button: ["onPress"],
  Select: ["onChange"],
  TextInput: ["onChange", "onSubmit"]
};
var LEAVES = /* @__PURE__ */ new Set([
  "Divider",
  "Spacer",
  "Icon",
  "Image",
  "Progress",
  "Meter",
  "Sparkline",
  "Chart",
  "Num",
  "Time",
  "Toggle",
  "Select",
  "TextInput"
]);
var REFUSED = {
  style: "plugins cannot set colours, fonts or sizes; use tone, size and gap",
  className: "there is no CSS; use tone, size and gap",
  class: "there is no CSS; use tone, size and gap",
  dangerouslySetInnerHTML: "text is always text, never HTML"
};
function locate(stack, skip) {
  for (const line of (stack ?? "").split("\n").slice(1)) {
    const match = /(?:\(|at )(?:file:\/\/)?(\/[^()]*?):(\d+):(\d+)\)?\s*$/.exec(line);
    if (match === null) {
      continue;
    }
    const file = decodeURIComponent(match[1] ?? "");
    if (skip.some((prefix) => file.startsWith(prefix))) {
      continue;
    }
    return { file, line: Number(match[2]), column: Number(match[3]) };
  }
  return void 0;
}
function place(source) {
  return source === void 0 ? void 0 : { file: source.fileName, line: source.lineNumber, column: source.columnNumber };
}
function token(text) {
  return text.replaceAll("~", "~0").replaceAll("/", "~1");
}
function isNothing(value) {
  return value === null || value === void 0 || typeof value === "boolean";
}
var KEY = /^[a-z0-9_.-]{1,64}$/;
var Compiler = class {
  problems = [];
  logic;
  each = 0;
  keys = /* @__PURE__ */ new Set();
  at;
  definition;
  skip;
  /** Set for a logic widget's tree: receives each control under its key. */
  controls;
  constructor(definition, skip, controls) {
    this.definition = definition;
    this.skip = skip;
    this.controls = controls;
  }
  problem(message, at = place(this.at)) {
    this.problems.push({ message, at });
  }
  /** Records an exception from the author's code. */
  caught(error) {
    if (error instanceof NeedsLogic) {
      this.logic ??= {
        what: error.what,
        at: place(error.source) ?? locate(error.stack, this.skip) ?? place(this.at)
      };
    } else if (error instanceof BuildError) {
      this.problem(error.message, place(error.source) ?? locate(error.stack, this.skip) ?? place(this.at));
    } else if (error instanceof Error) {
      this.problem(`${error.name}: ${error.message}`, locate(error.stack, this.skip) ?? place(this.at));
    } else {
      this.problem("the widget threw a value that is not an error", place(this.at));
    }
  }
  /** The root of a layout. */
  root(value) {
    return this.single(value, "a widget's layout", "single");
  }
  /** Flattens children: arrays, fragments and the author's own components. */
  expand(value, out) {
    if (isNothing(value)) {
      return;
    }
    if (Array.isArray(value)) {
      for (const item of value) {
        this.expand(item, out);
      }
      return;
    }
    if (!isElement(value)) {
      out.push(value);
      return;
    }
    const outer = this.at;
    this.at = value.source ?? outer;
    try {
      if (value.type === Fragment) {
        this.expand(value.props["children"], out);
      } else if (componentName(value.type) !== void 0) {
        out.push(value);
      } else if (typeof value.type === "string") {
        this.problem(
          `<${value.type}> is not a component: a widget has no HTML or SVG; build it from the SDK's components`
        );
      } else if (typeof value.type === "function" && bindingOf(value.type) === void 0) {
        try {
          this.expand(value.type({ ...value.props }), out);
        } catch (error) {
          this.caught(error);
        }
      } else {
        this.problem("an element whose type is not a component");
      }
    } finally {
      this.at = outer;
    }
  }
  /** The nodes `value` stands for at `position`. */
  nodes(value, position) {
    const entries = [];
    this.expand(value, entries);
    const nodes = [];
    for (const entry of entries) {
      if (isElement(entry)) {
        nodes.push(...this.element(entry, position));
      } else if (typeof entry === "function" && bindingOf(entry) === void 0) {
        this.problem("a function as a child: only <For> takes one");
      } else {
        this.problem("text or a binding outside <Text>: put it in <Text> (or <Badge>, <Button>, <Link>)");
      }
    }
    return nodes;
  }
  /** Exactly one node, as the root, a branch of <Show> or the child of <For> need. */
  single(value, what, position) {
    const before = this.problems.length;
    const nodes = this.nodes(value, position);
    if (nodes.length !== 1) {
      if (this.problems.length === before && this.logic === void 0) {
        this.problem(
          nodes.length === 0 ? `${what} renders nothing: it must be one element` : `${what} must be one element, not ${nodes.length}: wrap them in a <Stack>`
        );
      }
      return void 0;
    }
    return nodes[0];
  }
  element(element, position) {
    const outer = this.at;
    this.at = element.source ?? outer;
    try {
      return this.component(element, position);
    } catch (error) {
      this.caught(error);
      return [];
    } finally {
      this.at = outer;
    }
  }
  component(element, position) {
    const name = componentName(element.type) ?? "";
    const props = element.props;
    for (const handler of this.controls === void 0 ? HANDLERS[name] ?? [] : []) {
      if (typeof props[handler] === "function" && bindingOf(props[handler]) === void 0) {
        this.logic ??= { what: `${handler} on <${name}>`, at: place(this.at) };
        return [];
      }
    }
    let refused = false;
    for (const [prop, value] of Object.entries(props)) {
      if (prop === "children") {
        if (LEAVES.has(name) && !isNothing(value) && !(Array.isArray(value) && value.length === 0)) {
          this.problem(`<${name}> takes no children`);
          refused = true;
        }
      } else if (prop in REFUSED) {
        this.problem(`<${name}> has no ${prop}: ${REFUSED[prop]}`);
        refused = true;
      } else if (!(PROPS[name] ?? []).includes(prop)) {
        this.problem(`<${name}> has no prop ${prop}`);
        refused = true;
      } else if (typeof value === "function" && bindingOf(value) === void 0 && !(this.controls !== void 0 && (HANDLERS[name] ?? []).includes(prop))) {
        this.problem(
          `a function as prop ${prop} of <${name}>: a static widget runs no code in the browser; props are literals or bindings`
        );
        refused = true;
      }
    }
    if (typeof props["children"] === "function" && name !== "For" && bindingOf(props["children"]) === void 0) {
      this.problem(`a function as the child of <${name}>: only <For> takes one`);
      refused = true;
    }
    if (refused) {
      return [];
    }
    if (name === "ListItem" ? position !== "row" && position !== "each-row" : position === "each-row") {
      this.problem(
        name === "ListItem" ? "<ListItem> stands only in a <List>, or as the child of a <For> in a <List>" : `the child of a <For> in a <List> must be a <ListItem>, not <${name}>`
      );
      return [];
    }
    if (position === "row" && name !== "ListItem" && name !== "For") {
      this.problem(`a <List> holds <ListItem> rows (or a <For> of them), not <${name}>`);
      return [];
    }
    const node = this.build(name, element, position);
    return node === void 0 ? [] : Array.isArray(node) ? node : [node];
  }
  build(name, element, position) {
    const p = element.props;
    switch (name) {
      case "Stack":
        return {
          kind: "stack",
          direction: this.choice("direction", p["direction"], DIRECTIONS, "column"),
          gap: this.choice("gap", p["gap"], GAPS, "small"),
          children: this.nodes(p["children"], "child")
        };
      case "Grid":
        return { kind: "grid", columns: this.integer("columns", p["columns"]), children: this.nodes(p["children"], "child") };
      case "Divider":
        return { kind: "divider" };
      case "Spacer":
        return { kind: "spacer", size: this.choice("size", p["size"], GAPS, "medium") };
      case "Text":
        return {
          kind: "text",
          text: this.text(p["children"]),
          tone: this.choice("tone", p["tone"], TONES, "neutral"),
          size: this.choice("size", p["size"], TEXT_SIZES, "body")
        };
      case "Badge":
        return { kind: "badge", text: this.text(p["children"]), tone: this.choice("tone", p["tone"], TONES, "neutral") };
      case "Icon":
        return this.icon(p);
      case "Image":
        return this.image(p);
      case "Progress": {
        const node = {
          kind: "progress",
          value: this.number("value", p["value"]),
          max: this.number("max", p["max"]),
          tone: this.choice("tone", p["tone"], TONES, "accent")
        };
        if (p["label"] !== void 0) {
          node.label = this.text(p["label"]);
        }
        return node;
      }
      case "Meter":
        return {
          kind: "meter",
          label: this.text(p["label"]),
          value: this.number("value", p["value"]),
          max: this.number("max", p["max"]),
          tone: this.choice("tone", p["tone"], TONES, "accent"),
          tags: p["tags"] === void 0 ? [] : this.strings("tags", p["tags"], false)
        };
      case "Sparkline":
        return { kind: "sparkline", values: this.numbers("values", p["values"]), tone: this.choice("tone", p["tone"], TONES, "accent") };
      case "Chart":
        return this.chart(p);
      case "Num":
        return { kind: "number", value: this.number("value", p["value"]), format: this.format("format", p["format"], NUMBER_FORMAT) };
      case "Time":
        return { kind: "time", value: this.number("value", p["value"]), format: this.format("format", p["format"], TIME_FORMAT) };
      case "Link":
        return { kind: "link", url: this.literal("url", p["url"]), label: this.text(p["children"]) };
      case "List":
        return { kind: "list", items: this.nodes(p["children"], "row") };
      case "ListItem":
        return { kind: "list_item", key: this.key(element, true), children: this.nodes(p["children"], "child") };
      case "Button":
        return this.button(element);
      case "Toggle":
      case "Select":
      case "TextInput":
        if (this.controls !== void 0) {
          return this.control(name, element);
        }
        this.problem(
          `a <${name}> in a static widget does nothing: handle ${HANDLERS[name]?.[0]}, which makes the widget a logic widget`
        );
        return void 0;
      case "Show":
        return this.show(p["when"], p["children"], p["fallback"], position);
      case "Switch":
        return this.switch(p, position);
      case "Match":
        this.problem("<Match> stands only in a <Switch>");
        return void 0;
      case "For":
        return this.for(p, position);
      default:
        this.problem(`unknown component <${name}>`);
        return void 0;
    }
  }
  icon(p) {
    const tone = this.choice("tone", p["tone"], TONES, "neutral");
    if (p["name"] === void 0 === (p["asset"] === void 0)) {
      this.problem("<Icon> takes a name (from the browser's icons) or an asset (a PNG of the package), one of them");
      return void 0;
    }
    if (p["name"] !== void 0) {
      if (!ICON_NAMES.includes(p["name"])) {
        this.problem(
          `unknown icon ${JSON.stringify(p["name"])}: plugins may use ${ICON_NAMES.join(", ")} (the browser's security icons, such as the lock and the shield, are reserved)`
        );
        return void 0;
      }
      return { kind: "icon", name: p["name"], tone };
    }
    return { kind: "icon", asset: this.literal("asset", p["asset"]), tone };
  }
  image(p) {
    const fit = this.choice("fit", p["fit"], IMAGE_FITS, "contain");
    const max_px = this.integer("max_px", p["max_px"]);
    if (p["asset"] === void 0 === (p["data"] === void 0)) {
      this.problem("<Image> takes an asset (a PNG of the package) or data (a binding), one of them");
      return void 0;
    }
    if (p["asset"] !== void 0) {
      return { kind: "image", asset: this.literal("asset", p["asset"]), fit, max_px };
    }
    const data = this.plainBinding("data", p["data"]);
    return data === void 0 ? void 0 : { kind: "image", data, fit, max_px };
  }
  chart(p) {
    const chart = this.choice("chart", p["chart"], CHART_KINDS, void 0);
    const raw = p["series"];
    if (!Array.isArray(raw)) {
      this.problem("<Chart> needs series, a list of { label, tone, values }");
      return void 0;
    }
    const series = raw.map((s) => {
      const entry = typeof s === "object" && s !== null ? s : {};
      for (const field of Object.keys(entry)) {
        if (!["label", "tone", "values"].includes(field)) {
          this.problem(`a chart series has no field ${field}`);
        }
      }
      return {
        label: this.text(entry["label"]),
        tone: this.choice("tone", entry["tone"], TONES, void 0),
        values: this.numbers("values", entry["values"])
      };
    });
    const labels = p["labels"] === void 0 ? [] : this.strings("labels", p["labels"], true);
    return { kind: "chart", chart, series, labels };
  }
  /** A toggle, select or text input of a logic widget, recorded under its key. */
  control(name, element) {
    const p = element.props;
    const key = this.key(element, true);
    this.controls?.set(key, { name, props: p });
    switch (name) {
      case "Toggle":
        return {
          kind: "toggle",
          key,
          label: this.text(p["label"]),
          note: p["note"] === void 0 ? "" : this.text(p["note"]),
          on: this.boolean("on", p["on"], void 0),
          enabled: this.boolean("enabled", p["enabled"], true)
        };
      case "Select":
        return { kind: "select", key, options: this.options(p["options"]), value: this.literal("value", p["value"]) };
      default:
        return {
          kind: "text_input",
          key,
          placeholder: p["placeholder"] === void 0 ? "" : this.literal("placeholder", p["placeholder"]),
          max: this.integer("max", p["max"])
        };
    }
  }
  boolean(prop, value, fallback) {
    if (value === void 0 && fallback !== void 0) {
      return fallback;
    }
    if (typeof value === "boolean") {
      return value;
    }
    this.problem(`${prop} takes true or false`);
    return false;
  }
  options(value) {
    if (!Array.isArray(value)) {
      this.problem("options takes a list of { key, label }");
      return [];
    }
    return value.map((option) => {
      const entry = typeof option === "object" && option !== null ? option : {};
      for (const field of Object.keys(entry)) {
        if (field !== "key" && field !== "label") {
          this.problem(`an option has no field ${field}`);
        }
      }
      return { key: this.literal("key", entry["key"]), label: this.literal("label", entry["label"]) };
    });
  }
  button(element) {
    const p = element.props;
    if (this.controls !== void 0 && p["onPress"] !== void 0) {
      if (p["action"] !== void 0) {
        this.problem("a <Button> takes an action (a plugin command) or onPress, not both");
        return void 0;
      }
      const key = this.key(element, true);
      this.controls.set(key, { name: "Button", props: p });
      return {
        kind: "button",
        key,
        label: this.text(p["children"]),
        tone: this.choice("tone", p["tone"], TONES, "neutral")
      };
    }
    if (p["action"] === void 0) {
      this.problem(
        "a <Button> in a static widget needs an action (a plugin command), or onPress, which makes the widget a logic widget"
      );
      return void 0;
    }
    const action = this.literal("action", p["action"]);
    const node = {
      kind: "button",
      key: element.key === void 0 ? this.claim(action) : this.key(element, true),
      label: this.text(p["children"]),
      tone: this.choice("tone", p["tone"], TONES, "neutral"),
      action
    };
    return node;
  }
  show(when, children, fallback, position) {
    if (typeof when === "boolean") {
      return this.nodes(when ? children : fallback, position);
    }
    const test = this.test(when, "<Show>");
    if (test === void 0) {
      return void 0;
    }
    if (position === "row" || position === "each-row") {
      this.problem("a <Show> cannot choose rows of a <List>: put it inside the <ListItem>");
      return void 0;
    }
    const then = this.single(children, "the children of <Show>", "single");
    const otherwise = isNothing(fallback) ? void 0 : this.single(fallback, "the fallback of <Show>", "single");
    if (then === void 0) {
      return void 0;
    }
    const node = { kind: "when", test, then };
    if (otherwise !== void 0) {
      node.else = otherwise;
    }
    return node;
  }
  switch(p, position) {
    const entries = [];
    this.expand(p["children"], entries);
    const matches = [];
    for (const entry of entries) {
      if (isElement(entry) && componentName(entry.type) === "Match") {
        matches.push(entry);
      } else {
        this.problem("a <Switch> holds only <Match> elements");
      }
    }
    if (position === "row" || position === "each-row") {
      this.problem("a <Switch> cannot choose rows of a <List>: put it inside the <ListItem>");
      return void 0;
    }
    let rest = isNothing(p["fallback"]) ? [] : this.nodes(p["fallback"], position);
    for (const match of matches.reverse()) {
      const outer = this.at;
      this.at = match.source ?? outer;
      try {
        for (const prop of Object.keys(match.props)) {
          if (prop !== "when" && prop !== "children") {
            this.problem(`<Match> has no prop ${prop}`);
          }
        }
        const when = match.props["when"];
        if (typeof when === "boolean") {
          if (when) {
            rest = this.nodes(match.props["children"], position);
          }
          continue;
        }
        const test = this.test(when, "<Match>");
        const then = this.single(match.props["children"], "the children of <Match>", "single");
        if (test === void 0 || then === void 0) {
          continue;
        }
        if (rest.length > 1) {
          this.problem("the rest of a <Switch> must be one element: wrap it in a <Stack>");
          continue;
        }
        const node = { kind: "when", test, then };
        if (rest[0] !== void 0) {
          node.else = rest[0];
        }
        rest = [node];
      } finally {
        this.at = outer;
      }
    }
    return rest;
  }
  for(p, position) {
    if (this.controls !== void 0) {
      this.problem("<For> repeats a bound list: a logic widget repeats its values with .map()");
      return void 0;
    }
    if (position === "single") {
      this.problem("a <For> stands for several elements: put it in a <Stack>, <Grid> or <List>");
      return void 0;
    }
    const list = bindingOf(p["each"]);
    if (list === void 0) {
      this.problem("<For each> takes a binding to a list; repeat a fixed list with .map()");
      return void 0;
    }
    const each = this.pointer(list);
    const render = p["children"];
    if (typeof render !== "function" || bindingOf(render) !== void 0) {
      this.problem("<For> takes one function as its child: {(item) => ...}");
      return void 0;
    }
    let max;
    if (p["max"] !== void 0) {
      max = this.integer("max", p["max"]);
    }
    this.each += 1;
    let item;
    try {
      const value = render(makeBinding({ root: "item", path: [], depth: this.each }));
      item = this.single(value, "the child of <For>", position === "row" ? "each-row" : "single");
    } catch (error) {
      this.caught(error);
    } finally {
      this.each -= 1;
    }
    if (each === void 0 || item === void 0) {
      return void 0;
    }
    const node = { kind: "each", each, item };
    if (max !== void 0) {
      node.max = max;
    }
    return node;
  }
  /** The JSON pointer a binding stands for. */
  pointer(state) {
    if (this.controls !== void 0) {
      this.problem(`${describe(state)} is a binding: a logic widget renders values`);
      return void 0;
    }
    if (state.root === "data" && this.definition.data === void 0) {
      this.problem(`${describe(state)} is bound, but the widget declares no data source (data: "<source id>")`);
      return void 0;
    }
    if (state.root === "config" && this.definition.config === void 0) {
      this.problem(`${describe(state)} is bound, but the widget declares no configuration (config: "<schema path>")`);
      return void 0;
    }
    if (state.root === "item" && state.depth !== this.each) {
      this.problem(
        state.depth < this.each ? `the item of an outer <For> (${describe(state)}) cannot be used inside an inner <For>: only the innermost item is bound there` : `a <For> item (${describe(state)}) is used outside its <For>`
      );
      return void 0;
    }
    return "/" + [state.root, ...state.path].map(token).join("/");
  }
  test(when, what) {
    if (this.controls !== void 0) {
      this.problem(`${what} when takes a boolean in a logic widget`);
      return void 0;
    }
    const condition = conditionOf(when);
    const state = condition?.binding ?? bindingOf(when);
    if (state === void 0) {
      this.problem(`${what} when takes a binding, a test (eq, ne, lt, gt, exists) or a boolean`);
      return void 0;
    }
    const bind = this.pointer(state);
    if (bind === void 0) {
      return void 0;
    }
    if (condition === void 0 || condition.op === "exists") {
      return { bind, op: "exists" };
    }
    return { bind, op: condition.op, value: condition.value };
  }
  binding(state, format2) {
    const bind = this.pointer(state);
    if (bind === void 0) {
      return void 0;
    }
    return format2 === void 0 ? { bind } : { bind, format: format2 };
  }
  /** A binding where the value is not written as text: no format. */
  plainBinding(prop, value) {
    if (formattedOf(value) !== void 0) {
      this.problem(`${prop} takes a plain binding: format() is only for text`);
      return void 0;
    }
    const state = bindingOf(value);
    if (state === void 0) {
      this.problem(`${prop} takes a binding`);
      return void 0;
    }
    return this.binding(state, void 0);
  }
  /** A text from children or a prop. */
  text(value) {
    const flat = [];
    const flatten = (v) => {
      if (Array.isArray(v)) {
        v.forEach(flatten);
      } else if (!isNothing(v)) {
        flat.push(v);
      }
    };
    flatten(value);
    const parts = [];
    for (const part of flat) {
      const formatted = formattedOf(part);
      const state = formatted?.binding ?? bindingOf(part);
      if (state !== void 0) {
        const binding = this.binding(state, formatted?.format);
        if (binding !== void 0) {
          parts.push(binding);
        }
      } else if (typeof part === "string" || typeof part === "number" && Number.isFinite(part)) {
        const text = String(part);
        const last = parts.at(-1);
        if (typeof last === "string") {
          parts[parts.length - 1] = last + text;
        } else {
          parts.push(text);
        }
      } else if (isElement(part)) {
        this.problem(`<${componentName(part.type) ?? "an element"}> inside text: text holds only text and bindings`);
      } else {
        this.problem("text holds only strings, finite numbers and bindings");
      }
    }
    if (parts.length === 0) {
      return "";
    }
    if (parts.length === 1 && parts[0] !== void 0) {
      return parts[0];
    }
    return parts;
  }
  number(prop, value) {
    if (typeof value === "number" && Number.isFinite(value)) {
      return value;
    }
    if (bindingOf(value) !== void 0 || formattedOf(value) !== void 0) {
      return this.plainBinding(prop, value) ?? 0;
    }
    this.problem(`${prop} takes a finite number or a binding`);
    return 0;
  }
  numbers(prop, value) {
    if (Array.isArray(value)) {
      if (!value.every((n) => typeof n === "number" && Number.isFinite(n))) {
        this.problem(`${prop} takes finite numbers`);
        return [];
      }
      return value;
    }
    if (bindingOf(value) !== void 0 || formattedOf(value) !== void 0) {
      return this.plainBinding(prop, value) ?? [];
    }
    this.problem(`${prop} takes a list of numbers or a binding`);
    return [];
  }
  strings(prop, value, bindable) {
    if (Array.isArray(value) && value.every((s) => typeof s === "string")) {
      return value;
    }
    if (bindable && bindingOf(value) !== void 0) {
      return this.plainBinding(prop, value) ?? [];
    }
    this.problem(`${prop} takes a list of strings${bindable ? " or a binding" : ""}`);
    return [];
  }
  integer(prop, value) {
    if (typeof value === "number" && Number.isInteger(value)) {
      return value;
    }
    this.problem(`${prop} takes a whole number${bindingOf(value) === void 0 ? "" : ", not a binding"}`);
    return 0;
  }
  literal(prop, value) {
    if (typeof value === "string") {
      return value;
    }
    this.problem(`${prop} takes a string${bindingOf(value) === void 0 ? "" : ", not a binding"}`);
    return "";
  }
  format(prop, value, allowed) {
    if (typeof value === "string" && allowed.test(value)) {
      return value;
    }
    this.problem(`${prop} must match ${allowed.source}`);
    return "integer";
  }
  choice(prop, value, allowed, fallback) {
    if (value === void 0 && fallback !== void 0) {
      return fallback;
    }
    if (typeof value === "string" && allowed.includes(value)) {
      return value;
    }
    this.problem(
      `${prop} takes one of ${allowed.join(", ")}${bindingOf(value) === void 0 ? "" : ", not a binding"}`
    );
    return allowed[0];
  }
  /** The element's `key`, unique in the layout. */
  key(element, required) {
    if (typeof element.key !== "string") {
      if (required || element.key !== void 0) {
        this.problem(`<${componentName(element.type)}> needs a key, a string`);
      }
      return "";
    }
    if (this.controls !== void 0 && !KEY.test(element.key)) {
      this.problem(
        `key ${JSON.stringify(element.key)} of <${componentName(element.type)}>: a key is 1 to 64 characters of a-z, 0-9, '_', '.', '-'`
      );
    }
    return this.claim(element.key);
  }
  claim(key) {
    if (this.keys.has(key)) {
      this.problem(`key ${JSON.stringify(key)} is used twice: give each control and row its own key`);
    }
    this.keys.add(key);
    return key;
  }
};
function logicTree(definition, render, controls) {
  const compiler = new Compiler(definition, [], controls);
  let tree;
  try {
    tree = compiler.root(render());
  } catch (error) {
    compiler.caught(error);
  }
  if (tree === void 0 || compiler.problems.length > 0) {
    const problems = compiler.problems.map(
      (p) => p.at === void 0 ? p.message : `${p.message} (${p.at.file}:${p.at.line}:${p.at.column})`
    );
    throw new BuildError(`widget ${definition.id}: ${problems.join("; ") || "renders nothing"}`);
  }
  return tree;
}

// src/patch.ts
function token2(text) {
  return String(text).replaceAll("~", "~0").replaceAll("/", "~1");
}
function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function keysOf(list) {
  const keys = [];
  for (const item of list) {
    if (!isRecord(item) || typeof item["key"] !== "string" || keys.includes(item["key"])) {
      return void 0;
    }
    keys.push(item["key"]);
  }
  return keys;
}
function diff(before, after, path = "") {
  const ops = [];
  compare(before, after, path, ops);
  return ops;
}
function compare(before, after, path, ops) {
  if (Array.isArray(before) && Array.isArray(after)) {
    const beforeKeys = keysOf(before);
    const afterKeys = keysOf(after);
    if (beforeKeys !== void 0 && afterKeys !== void 0 && before.length > 0 && after.length > 0) {
      keyed(before, beforeKeys, after, afterKeys, path, ops);
    } else {
      positional(before, after, path, ops);
    }
    return;
  }
  if (isRecord(before) && isRecord(after) && before["kind"] === after["kind"]) {
    for (const field of Object.keys(before)) {
      if (!(field in after)) {
        ops.push({ op: "remove", path: `${path}/${token2(field)}` });
      }
    }
    for (const [field, value] of Object.entries(after)) {
      if (field in before) {
        compare(before[field], value, `${path}/${token2(field)}`, ops);
      } else {
        ops.push({ op: "add", path: `${path}/${token2(field)}`, value });
      }
    }
    return;
  }
  if (!same(before, after)) {
    ops.push({ op: "replace", path, value: after });
  }
}
function positional(before, after, path, ops) {
  const common = Math.min(before.length, after.length);
  for (let i = 0; i < common; i++) {
    compare(before[i], after[i], `${path}/${i}`, ops);
  }
  for (let i = before.length - 1; i >= after.length; i--) {
    ops.push({ op: "remove", path: `${path}/${i}` });
  }
  for (let i = before.length; i < after.length; i++) {
    ops.push({ op: "add", path: `${path}/${i}`, value: after[i] });
  }
}
function keyed(before, beforeKeys, after, afterKeys, path, ops) {
  const current = [...beforeKeys];
  for (let i = current.length - 1; i >= 0; i--) {
    if (!afterKeys.includes(current[i])) {
      ops.push({ op: "remove", path: `${path}/${i}` });
      current.splice(i, 1);
    }
  }
  afterKeys.forEach((key, j) => {
    const at = current.indexOf(key);
    if (at === -1) {
      ops.push({ op: "add", path: `${path}/${j}`, value: after[j] });
      current.splice(j, 0, key);
      return;
    }
    if (at !== j) {
      ops.push({ op: "move", from: `${path}/${at}`, path: `${path}/${j}` });
      current.splice(at, 1);
      current.splice(j, 0, key);
    }
    compare(before[beforeKeys.indexOf(key)], after[j], `${path}/${j}`, ops);
  });
}
function same(a, b) {
  if (a === b) {
    return true;
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((item, i) => same(item, b[i]));
  }
  if (isRecord(a) && isRecord(b)) {
    const fields = Object.keys(a);
    return fields.length === Object.keys(b).length && fields.every((f) => f in b && same(a[f], b[f]));
  }
  return false;
}

// src/logic.ts
var RequestError = class extends Error {
  code;
  detail;
  constructor(code, detail) {
    super(`${code}: ${detail}`);
    this.name = "RequestError";
    this.code = code;
    this.detail = detail;
  }
};
var LEVELS = { debug: 0, info: 1, warn: 2, error: 3 };
var REFUSALS = {
  400: "the host could not parse the request",
  413: "the request or its body is too large",
  429: "too many calls are outstanding"
};
var MIN_INTERVAL_MS = 1e3;
function describe2(error) {
  return error instanceof Error ? `${error.name}: ${error.message}` : String(error);
}
function changed(before, after) {
  return before === void 0 || after === void 0 || before.length !== after.length || before.some((value, i) => !Object.is(value, after[i]));
}
var Runtime = class {
  host;
  widgets = /* @__PURE__ */ new Map();
  copies = /* @__PURE__ */ new Map();
  calls = /* @__PURE__ */ new Map();
  timers = /* @__PURE__ */ new Map();
  data = /* @__PURE__ */ new Map();
  dirty = /* @__PURE__ */ new Set();
  config = {};
  granted = [];
  modals = /* @__PURE__ */ new Map();
  nextCall = 1;
  nextTimer = 1;
  scheduled = false;
  constructor(widgets, host) {
    this.host = host;
    for (const widget2 of widgets) {
      if (!isWidget(widget2)) {
        throw new TypeError("logic() takes the widgets made by widget()");
      }
      const id = widget2.definition.id;
      if (this.widgets.has(id)) {
        throw new TypeError(`logic() got two widgets with the id ${JSON.stringify(id)}`);
      }
      this.widgets.set(id, widget2);
    }
  }
  log(level, text) {
    this.host.log(LEVELS[level], text);
  }
  start(json) {
    const start2 = JSON.parse(json);
    this.config = start2.config;
    this.granted = start2.granted;
    for (const placed of start2.widgets) {
      this.place(placed.widget, placed.instance_key, placed.size);
    }
    this.flush();
  }
  handle(json, data) {
    const delivery = JSON.parse(json);
    switch (delivery.d) {
      case "reply":
        this.reply(delivery.call, delivery.result, data);
        break;
      case "component_action":
        this.action(delivery);
        break;
      case "timer": {
        const entry = this.timers.get(delivery.timer);
        if (entry === void 0) {
          this.log("warn", `a timer the logic runtime did not set fired: ${delivery.timer}`);
        } else if (entry.copy.shown && !entry.copy.removed) {
          entry.slot.callback();
        }
        break;
      }
      case "data":
        if (delivery.status >= 200 && delivery.status <= 299) {
          this.data.set(delivery.source, delivery.body);
          this.copies.forEach((copy) => this.dirty.add(copy));
        } else {
          this.log("warn", `data source ${delivery.source} answered ${delivery.status}; its last data stays`);
        }
        break;
      case "config_changed":
        this.config = delivery.config;
        this.copies.forEach((copy) => this.dirty.add(copy));
        break;
      case "grants_changed":
        this.granted = delivery.granted;
        this.copies.forEach((copy) => this.dirty.add(copy));
        break;
      case "events":
        this.events(delivery.batch, delivery.events);
        break;
      case "modal_closed": {
        const modal = this.modals.get(delivery.modal);
        this.modals.delete(delivery.modal);
        modal?.onClose?.(delivery.reason);
        break;
      }
      case "widget":
        this.widgetEvent(delivery);
        break;
      case "page_message":
        if (pageHandler === void 0) {
          this.log("warn", "a content script sent a message: call onPageMessage for it");
        } else {
          pageHandler({ tab: delivery.tab, frame: delivery.frame, origin: delivery.origin, data: delivery.data });
        }
        break;
      case "omnibox_input":
        if (omniboxHandler === void 0) {
          this.log("warn", "the address bar sent keyword input: call onOmniboxInput for it");
        } else {
          omniboxHandler({ input: delivery.input, text: delivery.text });
        }
        break;
      case "command": {
        const handler = commands.get(delivery.command);
        if (handler === void 0) {
          this.log("warn", `no handler for command ${delivery.command}: call onCommand for it`);
        } else {
          handler(delivery.context, delivery.gesture);
        }
        break;
      }
      default:
        this.log("warn", `the logic runtime has no use for a ${delivery.d} delivery`);
    }
    this.flush();
  }
  /** Sends `request`; the promise settles with its `reply`. */
  request(request2, body) {
    const call = this.nextCall;
    this.nextCall = call >= 4294967295 ? 1 : call + 1;
    const json = JSON.stringify({ call, request: request2 });
    const code = body === void 0 ? this.host.send(json) : this.host.send(json, body);
    if (code !== 0) {
      return Promise.reject(new RequestError(code, REFUSALS[code] ?? "the host refused the request"));
    }
    return new Promise((resolve, reject) => this.calls.set(call, { resolve, reject }));
  }
  reply(call, result, data) {
    const pending = this.calls.get(call);
    if (pending === void 0) {
      this.log("warn", `a reply to call ${call}, which is not outstanding`);
      return;
    }
    this.calls.delete(call);
    if ("ok" in result) {
      pending.resolve({ response: result.ok, data });
    } else {
      pending.reject(new RequestError(result.err.code, result.err.detail));
    }
  }
  /** Hands each event to the copies' handlers of its kind, then acknowledges the batch. */
  events(batch, events) {
    for (const event of events) {
      for (const copy of [...this.copies.values()]) {
        for (const slot of copy.slots) {
          if (slot.kind === "event" && slot.event === event.kind) {
            try {
              slot.handler(event);
            } catch (error) {
              this.log("error", `the ${event.kind} handler of widget ${copy.widget.definition.id}: ${describe2(error)}`);
            }
          }
        }
      }
    }
    this.request({ req: "ack", batch }).catch((error) => this.log("error", `ack of batch ${batch}: ${describe2(error)}`));
  }
  /** Opens modal `key` with the tree `render` returns (`modal_open`). */
  openModal(key, render, options) {
    const controls = /* @__PURE__ */ new Map();
    const tree = this.modalTree(key, render, controls);
    this.modals.set(key, { controls, onClose: options.onClose });
    return done(this.request({ req: "modal_open", modal: key, tree, size: options.size ?? "small", gesture: options.use.gesture }));
  }
  /** Replaces modal `key`'s tree (`modal_update`). */
  updateModal(key, render) {
    const modal = this.modals.get(key);
    if (modal === void 0) {
      return Promise.reject(new Error(`modal ${key} is not open`));
    }
    const controls = /* @__PURE__ */ new Map();
    const tree = this.modalTree(key, render, controls);
    modal.controls = controls;
    return done(this.request({ req: "modal_update", modal: key, tree }));
  }
  /** Closes modal `key` (`modal_close`); its `onClose` is not called. */
  closeModal(key) {
    this.modals.delete(key);
    return done(this.request({ req: "modal_close", modal: key }));
  }
  modalTree(key, render, controls) {
    const definition = { id: `modal ${key}`, title: key, placements: {} };
    return withHooks(this.noHooks(key), () => logicTree(definition, render, controls));
  }
  /** A modal's tree is rendered once per open or update: hooks are for widget copies. */
  noHooks(key) {
    const refuse = () => {
      throw new Error(`modal ${key}: hooks are for widget copies; keep the modal's state in the copy that opens it`);
    };
    return {
      useState: refuse,
      useEffect: refuse,
      useData: refuse,
      useConfig: () => this.config,
      useStorage: refuse,
      useInterval: refuse,
      useEvent: refuse,
      useGrants: () => this.granted,
      useMenu: refuse
    };
  }
  place(id, key, size) {
    const widget2 = this.widgets.get(id);
    if (widget2 === void 0) {
      this.log("warn", `copy ${key} of widget ${id}, which logic() was not given`);
      return;
    }
    const copy = {
      widget: widget2,
      key,
      size,
      slots: [],
      rendered: false,
      tree: void 0,
      controls: /* @__PURE__ */ new Map(),
      menu: /* @__PURE__ */ new Map(),
      shown: true,
      removed: false
    };
    this.copies.set(`${id}
${key}`, copy);
    this.dirty.add(copy);
  }
  widgetEvent(delivery) {
    const copy = this.copies.get(`${delivery.widget}
${delivery.instance_key}`);
    const event = delivery.event;
    if (copy === void 0) {
      if (event.kind === "resized") {
        this.place(delivery.widget, delivery.instance_key, event.size);
      } else if (event.kind === "placed") {
        this.log("info", `copy ${delivery.instance_key} of widget ${delivery.widget} renders when its size arrives`);
      }
      return;
    }
    switch (event.kind) {
      case "placed":
        break;
      case "removed":
        this.remove(copy);
        break;
      case "resized":
        copy.size = event.size;
        this.dirty.add(copy);
        break;
      case "shown":
      case "hidden":
        copy.shown = event.kind === "shown";
        this.arm(copy);
        break;
    }
  }
  remove(copy) {
    copy.removed = true;
    this.copies.delete(`${copy.widget.definition.id}
${copy.key}`);
    this.dirty.delete(copy);
    this.arm(copy);
    for (const slot of copy.slots) {
      if (slot.kind === "effect" && slot.cleanup !== void 0) {
        const cleanup = slot.cleanup;
        slot.cleanup = void 0;
        cleanup();
      } else if (slot.kind === "interval") {
        this.timers.delete(slot.timer);
      }
    }
  }
  action(delivery) {
    const use = { gesture: delivery.gesture };
    if (delivery.widget === void 0) {
      const modal = delivery.modal === void 0 ? void 0 : this.modals.get(delivery.modal);
      const control2 = modal?.controls.get(delivery.key);
      if (control2 === void 0) {
        this.log("warn", `action ${delivery.key} of modal ${delivery.modal}, which shows no such control`);
        return;
      }
      this.call(control2, delivery.value, use, delivery.key, `modal ${delivery.modal}`);
      return;
    }
    const id = delivery.widget;
    let copy;
    if (delivery.instance_key !== void 0) {
      copy = this.copies.get(`${id}
${delivery.instance_key}`);
    } else {
      const copies = [...this.copies.values()].filter((c) => c.widget.definition.id === id);
      if (copies.length > 1) {
        this.log("error", `action ${delivery.key} of widget ${id} names no copy, and ${copies.length} are placed`);
        return;
      }
      copy = copies[0];
    }
    const entry = copy?.menu.get(delivery.key);
    if (copy !== void 0 && entry !== void 0 && delivery.value === "press") {
      copy.menu.clear();
      const result = entry.onChoose?.(use);
      if (result instanceof Promise) {
        result.catch((error) => this.log("error", `menu entry ${delivery.key} of widget ${id}: ${describe2(error)}`));
      }
      return;
    }
    const control = copy?.controls.get(delivery.key);
    if (copy === void 0 || control === void 0) {
      this.log("warn", `action ${delivery.key} of widget ${id}, which shows no such control`);
      return;
    }
    this.call(control, delivery.value, use, delivery.key, `widget ${id}`);
  }
  /** Calls the handlers of `control` for `value`, each with `use` last. */
  call(control, value, use, key, place2) {
    const [sender, calls] = value === "press" ? ["Button", [["onPress", void 0]]] : "toggle" in value ? ["Toggle", [["onChange", value.toggle]]] : "select" in value ? ["Select", [["onChange", value.select]]] : "text" in value ? ["TextInput", [["onChange", value.text], ["onSubmit", value.text]]] : [void 0, []];
    if (control.name !== sender) {
      this.log("warn", `action ${key} of ${place2} sent a value its <${control.name}> does not send`);
      return;
    }
    for (const [name, argument] of calls) {
      const handler = control.props[name];
      if (typeof handler !== "function") {
        continue;
      }
      const result = name === "onPress" ? handler(use) : handler(argument, use);
      if (result instanceof Promise) {
        result.catch((error) => this.log("error", `${name} of ${key} in ${place2}: ${describe2(error)}`));
      }
    }
  }
  /** Renders the copies whose state changed after this promise job. */
  schedule(copy) {
    this.dirty.add(copy);
    if (this.scheduled) {
      return;
    }
    this.scheduled = true;
    void Promise.resolve().then(() => {
      this.scheduled = false;
      try {
        this.flush();
      } catch (error) {
        this.log("error", describe2(error));
      }
    });
  }
  flush() {
    while (this.dirty.size > 0) {
      const copies = [...this.dirty];
      this.dirty.clear();
      for (const copy of copies) {
        if (!copy.removed) {
          this.render(copy);
        }
      }
    }
  }
  render(copy) {
    const id = copy.widget.definition.id;
    const effects = [];
    let index = 0;
    const order = () => new Error(`widget ${id} called its hooks in another order or number than in its last render`);
    const slot = (kind, create) => {
      const existing = copy.slots[index];
      index += 1;
      if (existing === void 0) {
        if (copy.rendered) {
          throw order();
        }
        const created = create();
        copy.slots.push(created);
        return created;
      }
      if (existing.kind !== kind) {
        throw order();
      }
      return existing;
    };
    const hooks2 = {
      useState: (initial) => {
        const state = slot("state", () => {
          const created = {
            kind: "state",
            value: initial,
            set: (update) => {
              const next = typeof update === "function" ? update(created.value) : update;
              if (!copy.removed && !Object.is(created.value, next)) {
                created.value = next;
                this.schedule(copy);
              }
            }
          };
          return created;
        });
        return [state.value, state.set];
      },
      useEffect: (effect, deps) => {
        const state = slot("effect", () => ({ kind: "effect", deps: void 0, cleanup: void 0 }));
        if (!copy.rendered || changed(state.deps, deps)) {
          state.deps = deps;
          effects.push(() => {
            const cleanup = state.cleanup;
            state.cleanup = void 0;
            cleanup?.();
            const next = effect();
            state.cleanup = typeof next === "function" ? next : void 0;
          });
        }
      },
      useData: (source2) => this.data.get(source2),
      useConfig: () => this.config,
      useStorage: (key) => {
        const state = slot("storage", () => {
          const created = {
            kind: "storage",
            key,
            value: void 0,
            set: (next) => {
              if (copy.removed) {
                return;
              }
              created.value = next;
              this.schedule(copy);
              storage.set(created.key, next).catch((error) => {
                this.log("warn", `useStorage(${JSON.stringify(created.key)}) could not keep its value: ${String(error)}`);
              });
            }
          };
          storage.get(key).then(
            (value) => {
              if (!copy.removed && created.value === void 0 && value !== void 0) {
                created.value = value;
                this.schedule(copy);
              }
            },
            (error) => {
              this.log("warn", `useStorage(${JSON.stringify(key)}) could not read its value: ${String(error)}`);
            }
          );
          return created;
        });
        if (state.key !== key) {
          throw new Error(`useStorage keeps the key it was first called with (${JSON.stringify(state.key)})`);
        }
        return [state.value, state.set];
      },
      useInterval: (callback, ms) => {
        if (!Number.isInteger(ms) || ms < MIN_INTERVAL_MS) {
          throw new RangeError(`useInterval takes whole milliseconds, at least ${MIN_INTERVAL_MS}; got ${ms}`);
        }
        const state = slot("interval", () => {
          const created = {
            kind: "interval",
            timer: `t${this.nextTimer++}`,
            ms,
            callback,
            armed: void 0
          };
          this.timers.set(created.timer, { copy, slot: created });
          return created;
        });
        state.callback = callback;
        state.ms = ms;
      },
      useEvent: (event, handler) => {
        const state = slot("event", () => ({ kind: "event", event, handler }));
        state.event = event;
        state.handler = handler;
      },
      useGrants: () => this.granted,
      useMenu: () => (anchor, entries, use) => {
        copy.menu = new Map(entries.map((e) => [e.key, e]));
        const items = entries.map((e) => ({
          key: e.key,
          title: e.title,
          ...e.checked === void 0 ? {} : { checked: e.checked },
          ...e.disabled === void 0 ? {} : { disabled: e.disabled }
        }));
        return done(
          this.request({
            req: "menu_open",
            anchor: { widget: copy.widget.definition.id, instance_key: copy.key, key: anchor },
            items,
            gesture: use.gesture
          })
        );
      }
    };
    const source = copy.widget.definition.data;
    const context = {
      data: source === void 0 ? void 0 : this.data.get(source),
      config: this.config,
      size: copy.size
    };
    const controls = /* @__PURE__ */ new Map();
    const tree = withHooks(
      hooks2,
      () => logicTree(copy.widget.definition, () => copy.widget.render(context), controls)
    );
    if (copy.rendered && index !== copy.slots.length) {
      throw order();
    }
    copy.rendered = true;
    copy.controls = controls;
    this.send(copy, tree);
    this.arm(copy);
    for (const effect of effects) {
      effect();
    }
  }
  /** Sends `tree` whole, or as a patch of the last one when that is smaller. */
  send(copy, tree) {
    const widget2 = copy.widget.definition.id;
    const target = { widget: widget2, instance_key: copy.key };
    let request2;
    if (copy.tree === void 0) {
      request2 = { req: "widget_render", ...target, tree };
    } else {
      const patch = diff(copy.tree, tree);
      if (patch.length === 0) {
        return;
      }
      request2 = JSON.stringify(patch).length < JSON.stringify(tree).length ? { req: "widget_patch", ...target, patch } : { req: "widget_render", ...target, tree };
    }
    copy.tree = tree;
    this.request(request2).catch((error) => {
      this.log("error", `${request2.req} of widget ${widget2} copy ${copy.key}: ${describe2(error)}`);
      copy.tree = void 0;
    });
  }
  /** Sets the browser timers of the copy's intervals while it is shown, clears them otherwise. */
  arm(copy) {
    const wanted = copy.shown && !copy.removed;
    for (const slot of copy.slots) {
      if (slot.kind !== "interval" || slot.armed === (wanted ? slot.ms : void 0)) {
        continue;
      }
      const requests = [];
      if (slot.armed !== void 0) {
        requests.push({ req: "timer_clear", timer: slot.timer });
      }
      if (wanted) {
        requests.push({ req: "timer_set", timer: slot.timer, after_ms: slot.ms, every_ms: slot.ms });
      }
      slot.armed = wanted ? slot.ms : void 0;
      for (const request2 of requests) {
        this.request(request2).catch((error) => {
          this.log("error", `${request2.req} ${slot.timer} of widget ${copy.widget.definition.id}: ${describe2(error)}`);
        });
      }
    }
  }
};
var runtime;
var commands = /* @__PURE__ */ new Map();
var pageHandler;
var omniboxHandler;
function logic(widgets, host) {
  const nl = host ?? globalThis.nl;
  if (nl === void 0) {
    throw new Error("logic() runs in the plugin host, which provides the global nl; pass a host to run it elsewhere");
  }
  const created = new Runtime(widgets, nl);
  runtime = created;
  return {
    start: (json) => created.start(json),
    handle: (json, data) => created.handle(json, data)
  };
}
function active2() {
  if (runtime === void 0) {
    throw new Error("requests need the logic runtime: call logic() first");
  }
  return runtime;
}
function request(request2, body) {
  return active2().request(request2, body);
}
async function done(answer) {
  await answer;
}
function notify(text) {
  return done(request({ req: "notify", text }));
}
function expect(answer, kind) {
  if (answer.response.res !== kind) {
    throw new Error(`expected a ${kind} answer, got ${answer.response.res}`);
  }
  return answer.response;
}
var storage = {
  async get(key) {
    try {
      return expect(await request({ req: "storage_get", key }), "value").value;
    } catch (error) {
      if (error instanceof RequestError && error.code === 404) {
        return void 0;
      }
      throw error;
    }
  },
  set: (key, value) => done(request({ req: "storage_set", key, value })),
  delete: (key) => done(request({ req: "storage_delete", key })),
  /** Keys in order, at most `limit` (1 to 1,000) after `after`; `more` when others follow. */
  async list(options = {}) {
    const answer = expect(
      await request({
        req: "storage_list",
        limit: options.limit ?? 100,
        ...options.prefix === void 0 ? {} : { prefix: options.prefix },
        ...options.after === void 0 ? {} : { after: options.after }
      }),
      "keys"
    );
    return { keys: answer.keys, more: answer.more };
  },
  async usage() {
    const answer = expect(await request({ req: "storage_usage" }), "usage");
    return { bytes: answer.bytes, keys: answer.keys, quotaBytes: answer.quota_bytes, maxKeys: answer.max_keys };
  }
};

// src/jsx-runtime.ts
function jsx(type, props, key) {
  return createElement(type, props, key, void 0);
}
var jsxs = jsx;

// ../../examples/plugins/demo-counter/src/widgets.tsx
function refusal(error) {
  if (!(error instanceof RequestError)) return "failed";
  switch (error.code) {
    case 403:
      return "not allowed: grant notify";
    case 429:
      return "one notice per 10 s, try again";
    case 501:
    case 503:
      return `not available yet (${error.code})`;
    default:
      return `refused (${error.code})`;
  }
}
var counter = widget(
  {
    id: "counter",
    title: "Demo counter",
    placements: { "sidebar.top": { sizes: ["s", "m"] }, "sidebar.bottom": { sizes: ["s", "m"] } },
    default_placement: { placement: "sidebar.top", size: "s" }
  },
  () => {
    const [stored, setStored] = useStorage("count");
    const count = stored ?? 0;
    const [tabs2, setTabs] = useState(0);
    const [shown, setShown] = useState(0);
    const [notice, setNotice] = useState(void 0);
    const grants = useGrants();
    const menu = useMenu();
    useEvent("tab.created", () => setTabs((n) => n + 1));
    useInterval(() => setShown((n) => n + 1), 1e3);
    const tell = async () => {
      setNotice("sending\u2026");
      try {
        await notify(`The counter is at ${count}`);
        setNotice("sent");
      } catch (error) {
        setNotice(refusal(error));
      }
    };
    return /* @__PURE__ */ jsxs(Stack, { gap: "small", children: [
      /* @__PURE__ */ jsxs(Text, { tone: count > 0 ? "accent" : "neutral", children: [
        "Count: ",
        count
      ] }),
      /* @__PURE__ */ jsxs(Stack, { direction: "row", gap: "small", children: [
        /* @__PURE__ */ jsx(Button, { tone: "accent", onPress: () => setStored(count + 1), children: "+1" }, "add"),
        /* @__PURE__ */ jsx(Button, { onPress: tell, children: "Notify me" }, "notify"),
        /* @__PURE__ */ jsx(
          Button,
          {
            onPress: (use) => menu(
              "more",
              [
                { key: "reset", title: "Reset counter", disabled: count === 0, onChoose: () => setStored(0) },
                { key: "reset-tabs", title: "Reset tab count", disabled: tabs2 === 0, onChoose: () => setTabs(0) }
              ],
              use
            ),
            children: "More"
          },
          "more"
        )
      ] }),
      /* @__PURE__ */ jsx(Text, { size: "small", children: grants.includes("tabs.read") ? `Tabs opened: ${tabs2}` : "Grant tabs.read to count tabs" }),
      /* @__PURE__ */ jsxs(Text, { size: "small", children: [
        "Shown for ",
        shown,
        " s"
      ] }),
      notice !== void 0 && /* @__PURE__ */ jsxs(Badge, { tone: notice === "sent" ? "positive" : "warning", children: [
        "Notify: ",
        notice
      ] })
    ] });
  }
);

// ../../examples/plugins/demo-counter/src/logic.tsx
var { start, handle } = logic([counter]);
export {
  handle,
  start
};
