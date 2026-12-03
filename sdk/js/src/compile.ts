// The static compiler: runs each exported widget once per size with binding proxies
// and turns the elements it returns into the browser's widget layout
// (`plugins::layout::WidgetNode`), or says why it cannot.
//
// It checks what only the source can show (unknown components and props, `style`,
// functions as props, misused bindings, controls that need logic) and reports each with
// the place it was written. The limits of the vocabulary (nodes, depth, text length,
// pointers, keys) are the browser's validator's to check, on the output.
//
// The logic runtime (`logic.ts`) uses the same compiler for the trees of logic
// widgets, built at run time from plain values: there, handlers are recorded under
// their control's key instead of making the widget a logic widget, bindings and <For>
// are refused, and keys are checked against the protocol's grammar, because the
// browser would refuse the whole update for one bad key.

import {
  BuildError,
  bindingOf,
  conditionOf,
  describe,
  formattedOf,
  Fragment,
  isElement,
  makeBinding,
  NeedsLogic,
  type BindingState,
  type Condition,
  type Element,
  type Source,
} from "./core.ts";
import { componentName, Match, Show, Switch } from "./components.ts";
import { isLayout, LAYOUT_BINDINGS, LAYOUT_KINDS, layoutContext, type ThemeLayout } from "./layout.ts";
import { isWidget, type Widget, type WidgetDefinition } from "./widget.ts";
import {
  CHART_KINDS,
  DIRECTIONS,
  GAPS,
  ICON_NAMES,
  IMAGE_FITS,
  NUMBER_FORMAT,
  SIZE_CLASSES,
  TEXT_SIZES,
  TIME_FORMAT,
  TONES,
  type Bindable,
  type Binding,
  type Format,
  type LayoutNode,
  type LayoutTest,
  type SizeClass,
  type TextPart,
  type Test,
  type TextValue,
  type WidgetNode,
} from "./wire.ts";

/** A place in a source file: the path as the transform or the stack names it. */
export interface Place {
  file: string;
  line: number;
  column: number;
}

export interface Problem {
  message: string;
  at: Place | undefined;
}

/**
 * A widget file (widgets.md, section 1.1): a static widget's, with a layout per size, or
 * a logic widget's, whose trees its logic sends.
 */
export interface WidgetFile {
  id: string;
  title: string;
  placements: Record<string, { sizes: SizeClass[] }>;
  default_placement?: { placement: string; size: SizeClass };
  layouts: Record<string, WidgetNode>;
  data?: string;
  config?: string;
  logic: boolean;
  multiple?: boolean;
  pause_when_hidden?: boolean;
}

export type Outcome =
  | { kind: "widget"; id: string; file: WidgetFile }
  | { kind: "logic"; id: string; what: string; at: Place | undefined; file: WidgetFile }
  | { kind: "layout"; id: string; file: LayoutNode }
  | { kind: "errors"; id: string | undefined; problems: Problem[] };

/** Props each component takes besides `children`. */
const PROPS: Record<string, readonly string[]> = {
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
  For: ["each", "max"],
};

/** Event handlers: a function here makes the widget a logic widget. */
const HANDLERS: Record<string, readonly string[]> = {
  Toggle: ["onChange"],
  Button: ["onPress"],
  Select: ["onChange"],
  TextInput: ["onChange", "onSubmit"],
};

/** Components without children. */
const LEAVES = new Set([
  "Divider", "Spacer", "Icon", "Image", "Progress", "Meter", "Sparkline", "Chart", "Num",
  "Time", "Toggle", "Select", "TextInput",
]);

/** Props that exist on the web but never here, with the reason given to the author. */
const REFUSED: Record<string, string> = {
  style: "plugins cannot set colours, fonts or sizes; use tone, size and gap",
  className: "there is no CSS; use tone, size and gap",
  class: "there is no CSS; use tone, size and gap",
  dangerouslySetInnerHTML: "text is always text, never HTML",
};

const CONTRIBUTION_ID = /^[a-z0-9_-]{1,32}$/;

/** Where the node being compiled may stand. */
type Position = "single" | "child" | "row" | "each-row";

/** The first frame of `stack` outside the SDK and the bundle, as a place. */
function locate(stack: string | undefined, skip: readonly string[]): Place | undefined {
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
  return undefined;
}

function place(source: Source | undefined): Place | undefined {
  return source === undefined
    ? undefined
    : { file: source.fileName, line: source.lineNumber, column: source.columnNumber };
}

/** Escapes a JSON pointer token (RFC 6901). */
function token(text: string): string {
  return text.replaceAll("~", "~0").replaceAll("/", "~1");
}

function isNothing(value: unknown): boolean {
  return value === null || value === undefined || typeof value === "boolean";
}

/** A control of a logic widget's tree: its component and the props with its handlers. */
export interface Control {
  name: string;
  props: Readonly<Record<string, unknown>>;
}

/** A key the protocol accepts (`ipc::names::Key`): 1 to 64 of `a-z 0-9 _ . -`. */
const KEY = /^[a-z0-9_.-]{1,64}$/;

/** Compiles one size of one widget. */
class Compiler {
  readonly problems: Problem[] = [];
  logic: { what: string; at: Place | undefined } | undefined;
  private each = 0;
  private readonly keys = new Set<string>();
  private at: Source | undefined;

  private readonly definition: WidgetDefinition;
  private readonly skip: readonly string[];
  /** Set for a logic widget's tree: receives each control under its key. */
  private readonly controls: Map<string, Control> | undefined;

  constructor(definition: WidgetDefinition, skip: readonly string[], controls?: Map<string, Control>) {
    this.definition = definition;
    this.skip = skip;
    this.controls = controls;
  }

  problem(message: string, at: Place | undefined = place(this.at)): void {
    this.problems.push({ message, at });
  }

  /** Records an exception from the author's code. */
  caught(error: unknown): void {
    if (error instanceof NeedsLogic) {
      this.logic ??= {
        what: error.what,
        at: place(error.source) ?? locate(error.stack, this.skip) ?? place(this.at),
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
  root(value: unknown): WidgetNode | undefined {
    return this.single(value, "a widget's layout", "single");
  }

  /** Flattens children: arrays, fragments and the author's own components. */
  private expand(value: unknown, out: unknown[]): void {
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
      } else if (componentName(value.type) !== undefined) {
        out.push(value);
      } else if (typeof value.type === "string") {
        this.problem(
          `<${value.type}> is not a component: a widget has no HTML or SVG; build it from the SDK's components`,
        );
      } else if (typeof value.type === "function" && bindingOf(value.type) === undefined) {
        try {
          this.expand((value.type as (props: unknown) => unknown)({ ...value.props }), out);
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
  private nodes(value: unknown, position: Position): WidgetNode[] {
    const entries: unknown[] = [];
    this.expand(value, entries);
    const nodes: WidgetNode[] = [];
    for (const entry of entries) {
      if (isElement(entry)) {
        nodes.push(...this.element(entry, position));
      } else if (typeof entry === "function" && bindingOf(entry) === undefined) {
        this.problem("a function as a child: only <For> takes one");
      } else {
        this.problem("text or a binding outside <Text>: put it in <Text> (or <Badge>, <Button>, <Link>)");
      }
    }
    return nodes;
  }

  /** Exactly one node, as the root, a branch of <Show> or the child of <For> need. */
  private single(value: unknown, what: string, position: Position): WidgetNode | undefined {
    const before = this.problems.length;
    const nodes = this.nodes(value, position);
    if (nodes.length !== 1) {
      // Elements refused above already said why they are missing.
      if (this.problems.length === before && this.logic === undefined) {
        this.problem(
          nodes.length === 0
            ? `${what} renders nothing: it must be one element`
            : `${what} must be one element, not ${nodes.length}: wrap them in a <Stack>`,
        );
      }
      return undefined;
    }
    return nodes[0];
  }

  private element(element: Element, position: Position): WidgetNode[] {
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

  private component(element: Element, position: Position): WidgetNode[] {
    const name = componentName(element.type) ?? "";
    const props = element.props;
    for (const handler of this.controls === undefined ? (HANDLERS[name] ?? []) : []) {
      if (typeof props[handler] === "function" && bindingOf(props[handler]) === undefined) {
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
      } else if (
        typeof value === "function" &&
        bindingOf(value) === undefined &&
        !(this.controls !== undefined && (HANDLERS[name] ?? []).includes(prop))
      ) {
        this.problem(
          `a function as prop ${prop} of <${name}>: a static widget runs no code in the browser; ` +
            "props are literals or bindings",
        );
        refused = true;
      }
    }
    if (typeof props["children"] === "function" && name !== "For" && bindingOf(props["children"]) === undefined) {
      this.problem(`a function as the child of <${name}>: only <For> takes one`);
      refused = true;
    }
    if (refused) {
      return [];
    }
    if (name === "ListItem" ? position !== "row" && position !== "each-row" : position === "each-row") {
      this.problem(
        name === "ListItem"
          ? "<ListItem> stands only in a <List>, or as the child of a <For> in a <List>"
          : `the child of a <For> in a <List> must be a <ListItem>, not <${name}>`,
      );
      return [];
    }
    if (position === "row" && name !== "ListItem" && name !== "For") {
      this.problem(`a <List> holds <ListItem> rows (or a <For> of them), not <${name}>`);
      return [];
    }
    const node = this.build(name, element, position);
    return node === undefined ? [] : Array.isArray(node) ? node : [node];
  }

  private build(name: string, element: Element, position: Position): WidgetNode | WidgetNode[] | undefined {
    const p = element.props;
    switch (name) {
      case "Stack":
        return {
          kind: "stack",
          direction: this.choice("direction", p["direction"], DIRECTIONS, "column"),
          gap: this.choice("gap", p["gap"], GAPS, "small"),
          children: this.nodes(p["children"], "child"),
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
          size: this.choice("size", p["size"], TEXT_SIZES, "body"),
        };
      case "Badge":
        return { kind: "badge", text: this.text(p["children"]), tone: this.choice("tone", p["tone"], TONES, "neutral") };
      case "Icon":
        return this.icon(p);
      case "Image":
        return this.image(p);
      case "Progress": {
        const node: WidgetNode = {
          kind: "progress",
          value: this.number("value", p["value"]),
          max: this.number("max", p["max"]),
          tone: this.choice("tone", p["tone"], TONES, "accent"),
        };
        if (p["label"] !== undefined) {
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
          tags: p["tags"] === undefined ? [] : this.strings("tags", p["tags"], false) as string[],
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
        if (this.controls !== undefined) {
          return this.control(name, element);
        }
        this.problem(
          `a <${name}> in a static widget does nothing: handle ${HANDLERS[name]?.[0]}, which makes the widget a logic widget`,
        );
        return undefined;
      case "Show":
        return this.show(p["when"], p["children"], p["fallback"], position);
      case "Switch":
        return this.switch(p, position);
      case "Match":
        this.problem("<Match> stands only in a <Switch>");
        return undefined;
      case "For":
        return this.for(p, position);
      default:
        this.problem(`unknown component <${name}>`);
        return undefined;
    }
  }

  private icon(p: Readonly<Record<string, unknown>>): WidgetNode | undefined {
    const tone = this.choice("tone", p["tone"], TONES, "neutral");
    if ((p["name"] === undefined) === (p["asset"] === undefined)) {
      this.problem("<Icon> takes a name (from the browser's icons) or an asset (a PNG of the package), one of them");
      return undefined;
    }
    if (p["name"] !== undefined) {
      if (!(ICON_NAMES as readonly unknown[]).includes(p["name"])) {
        this.problem(
          `unknown icon ${JSON.stringify(p["name"])}: plugins may use ${ICON_NAMES.join(", ")} ` +
            "(the browser's security icons, such as the lock and the shield, are reserved)",
        );
        return undefined;
      }
      return { kind: "icon", name: p["name"] as (typeof ICON_NAMES)[number], tone };
    }
    return { kind: "icon", asset: this.literal("asset", p["asset"]), tone };
  }

  private image(p: Readonly<Record<string, unknown>>): WidgetNode | undefined {
    const fit = this.choice("fit", p["fit"], IMAGE_FITS, "contain");
    const max_px = this.integer("max_px", p["max_px"]);
    if ((p["asset"] === undefined) === (p["data"] === undefined)) {
      this.problem("<Image> takes an asset (a PNG of the package) or data (a binding), one of them");
      return undefined;
    }
    if (p["asset"] !== undefined) {
      return { kind: "image", asset: this.literal("asset", p["asset"]), fit, max_px };
    }
    const data = this.plainBinding("data", p["data"]);
    return data === undefined ? undefined : { kind: "image", data, fit, max_px };
  }

  private chart(p: Readonly<Record<string, unknown>>): WidgetNode | undefined {
    const chart = this.choice("chart", p["chart"], CHART_KINDS, undefined);
    const raw = p["series"];
    if (!Array.isArray(raw)) {
      this.problem("<Chart> needs series, a list of { label, tone, values }");
      return undefined;
    }
    const series = raw.map((s: unknown) => {
      const entry = (typeof s === "object" && s !== null ? s : {}) as Record<string, unknown>;
      for (const field of Object.keys(entry)) {
        if (!["label", "tone", "values"].includes(field)) {
          this.problem(`a chart series has no field ${field}`);
        }
      }
      return {
        label: this.text(entry["label"]),
        tone: this.choice("tone", entry["tone"], TONES, undefined),
        values: this.numbers("values", entry["values"]),
      };
    });
    const labels = p["labels"] === undefined ? [] : this.strings("labels", p["labels"], true);
    return { kind: "chart", chart, series, labels };
  }

  /** A toggle, select or text input of a logic widget, recorded under its key. */
  private control(name: string, element: Element): WidgetNode {
    const p = element.props;
    const key = this.key(element, true);
    this.controls?.set(key, { name, props: p });
    switch (name) {
      case "Toggle":
        return {
          kind: "toggle",
          key,
          label: this.text(p["label"]),
          note: p["note"] === undefined ? "" : this.text(p["note"]),
          on: this.boolean("on", p["on"], undefined),
          enabled: this.boolean("enabled", p["enabled"], true),
        };
      case "Select":
        return { kind: "select", key, options: this.options(p["options"]), value: this.literal("value", p["value"]) };
      default:
        return {
          kind: "text_input",
          key,
          placeholder: p["placeholder"] === undefined ? "" : this.literal("placeholder", p["placeholder"]),
          max: this.integer("max", p["max"]),
        };
    }
  }

  private boolean(prop: string, value: unknown, fallback: boolean | undefined): boolean {
    if (value === undefined && fallback !== undefined) {
      return fallback;
    }
    if (typeof value === "boolean") {
      return value;
    }
    this.problem(`${prop} takes true or false`);
    return false;
  }

  private options(value: unknown): { key: string; label: string }[] {
    if (!Array.isArray(value)) {
      this.problem("options takes a list of { key, label }");
      return [];
    }
    return value.map((option: unknown) => {
      const entry = (typeof option === "object" && option !== null ? option : {}) as Record<string, unknown>;
      for (const field of Object.keys(entry)) {
        if (field !== "key" && field !== "label") {
          this.problem(`an option has no field ${field}`);
        }
      }
      return { key: this.literal("key", entry["key"]), label: this.literal("label", entry["label"]) };
    });
  }

  private button(element: Element): WidgetNode | undefined {
    const p = element.props;
    if (this.controls !== undefined && p["onPress"] !== undefined) {
      if (p["action"] !== undefined) {
        this.problem("a <Button> takes an action (a plugin command) or onPress, not both");
        return undefined;
      }
      const key = this.key(element, true);
      this.controls.set(key, { name: "Button", props: p });
      return {
        kind: "button",
        key,
        label: this.text(p["children"]),
        tone: this.choice("tone", p["tone"], TONES, "neutral"),
      };
    }
    if (p["action"] === undefined) {
      this.problem(
        "a <Button> in a static widget needs an action (a plugin command), or onPress, which makes the widget a logic widget",
      );
      return undefined;
    }
    const action = this.literal("action", p["action"]);
    const node: WidgetNode = {
      kind: "button",
      key: element.key === undefined ? this.claim(action) : this.key(element, true),
      label: this.text(p["children"]),
      tone: this.choice("tone", p["tone"], TONES, "neutral"),
      action,
    };
    return node;
  }

  private show(when: unknown, children: unknown, fallback: unknown, position: Position): WidgetNode | WidgetNode[] | undefined {
    if (typeof when === "boolean") {
      return this.nodes(when ? children : fallback, position);
    }
    const test = this.test(when, "<Show>");
    if (test === undefined) {
      return undefined;
    }
    if (position === "row" || position === "each-row") {
      this.problem("a <Show> cannot choose rows of a <List>: put it inside the <ListItem>");
      return undefined;
    }
    const then = this.single(children, "the children of <Show>", "single");
    const otherwise = isNothing(fallback) ? undefined : this.single(fallback, "the fallback of <Show>", "single");
    if (then === undefined) {
      return undefined;
    }
    const node: WidgetNode = { kind: "when", test, then };
    if (otherwise !== undefined) {
      node.else = otherwise;
    }
    return node;
  }

  private switch(p: Readonly<Record<string, unknown>>, position: Position): WidgetNode[] | undefined {
    const entries: unknown[] = [];
    this.expand(p["children"], entries);
    const matches: Element[] = [];
    for (const entry of entries) {
      if (isElement(entry) && componentName(entry.type) === "Match") {
        matches.push(entry);
      } else {
        this.problem("a <Switch> holds only <Match> elements");
      }
    }
    if (position === "row" || position === "each-row") {
      this.problem("a <Switch> cannot choose rows of a <List>: put it inside the <ListItem>");
      return undefined;
    }
    // The first match that holds wins: build from the last, each test wrapping the rest.
    let rest: WidgetNode[] = isNothing(p["fallback"]) ? [] : this.nodes(p["fallback"], position);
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
        if (test === undefined || then === undefined) {
          continue;
        }
        if (rest.length > 1) {
          this.problem("the rest of a <Switch> must be one element: wrap it in a <Stack>");
          continue;
        }
        const node: WidgetNode = { kind: "when", test, then };
        if (rest[0] !== undefined) {
          node.else = rest[0];
        }
        rest = [node];
      } finally {
        this.at = outer;
      }
    }
    return rest;
  }

  private for(p: Readonly<Record<string, unknown>>, position: Position): WidgetNode | undefined {
    if (this.controls !== undefined) {
      this.problem("<For> repeats a bound list: a logic widget repeats its values with .map()");
      return undefined;
    }
    if (position === "single") {
      this.problem("a <For> stands for several elements: put it in a <Stack>, <Grid> or <List>");
      return undefined;
    }
    const list = bindingOf(p["each"]);
    if (list === undefined) {
      this.problem("<For each> takes a binding to a list; repeat a fixed list with .map()");
      return undefined;
    }
    const each = this.pointer(list);
    const render = p["children"];
    if (typeof render !== "function" || bindingOf(render) !== undefined) {
      this.problem("<For> takes one function as its child: {(item) => ...}");
      return undefined;
    }
    let max: number | undefined;
    if (p["max"] !== undefined) {
      max = this.integer("max", p["max"]);
    }
    this.each += 1;
    let item: WidgetNode | undefined;
    try {
      const value = (render as (item: unknown) => unknown)(makeBinding({ root: "item", path: [], depth: this.each }));
      item = this.single(value, "the child of <For>", position === "row" ? "each-row" : "single");
    } catch (error) {
      this.caught(error);
    } finally {
      this.each -= 1;
    }
    if (each === undefined || item === undefined) {
      return undefined;
    }
    const node: WidgetNode = { kind: "each", each, item };
    if (max !== undefined) {
      node.max = max;
    }
    return node;
  }

  /** The JSON pointer a binding stands for. */
  private pointer(state: BindingState): string | undefined {
    if (this.controls !== undefined) {
      this.problem(`${describe(state)} is a binding: a logic widget renders values`);
      return undefined;
    }
    if (state.root === "data" && this.definition.data === undefined) {
      this.problem(`${describe(state)} is bound, but the widget declares no data source (data: "<source id>")`);
      return undefined;
    }
    if (state.root === "config" && this.definition.config === undefined) {
      this.problem(`${describe(state)} is bound, but the widget declares no configuration (config: "<schema path>")`);
      return undefined;
    }
    if (state.root === "item" && state.depth !== this.each) {
      this.problem(
        state.depth < this.each
          ? `the item of an outer <For> (${describe(state)}) cannot be used inside an inner <For>: only the innermost item is bound there`
          : `a <For> item (${describe(state)}) is used outside its <For>`,
      );
      return undefined;
    }
    return "/" + [state.root, ...state.path].map(token).join("/");
  }

  private test(when: unknown, what: string): Test | undefined {
    if (this.controls !== undefined) {
      this.problem(`${what} when takes a boolean in a logic widget`);
      return undefined;
    }
    const condition: Condition | undefined = conditionOf(when);
    const state = condition?.binding ?? bindingOf(when);
    if (state === undefined) {
      this.problem(`${what} when takes a binding, a test (eq, ne, lt, gt, exists) or a boolean`);
      return undefined;
    }
    const bind = this.pointer(state);
    if (bind === undefined) {
      return undefined;
    }
    if (condition === undefined || condition.op === "exists") {
      return { bind, op: "exists" };
    }
    return { bind, op: condition.op, value: condition.value as string | number | boolean };
  }

  private binding(state: BindingState, format: Format | undefined): Binding | undefined {
    const bind = this.pointer(state);
    if (bind === undefined) {
      return undefined;
    }
    return format === undefined ? { bind } : { bind, format };
  }

  /** A binding where the value is not written as text: no format. */
  private plainBinding(prop: string, value: unknown): Binding | undefined {
    if (formattedOf(value) !== undefined) {
      this.problem(`${prop} takes a plain binding: format() is only for text`);
      return undefined;
    }
    const state = bindingOf(value);
    if (state === undefined) {
      this.problem(`${prop} takes a binding`);
      return undefined;
    }
    return this.binding(state, undefined);
  }

  /** A text from children or a prop. */
  private text(value: unknown): TextValue {
    const flat: unknown[] = [];
    const flatten = (v: unknown): void => {
      if (Array.isArray(v)) {
        v.forEach(flatten);
      } else if (!isNothing(v)) {
        flat.push(v);
      }
    };
    flatten(value);
    const parts: TextPart[] = [];
    for (const part of flat) {
      const formatted = formattedOf(part);
      const state = formatted?.binding ?? bindingOf(part);
      if (state !== undefined) {
        const binding = this.binding(state, formatted?.format);
        if (binding !== undefined) {
          parts.push(binding);
        }
      } else if (typeof part === "string" || (typeof part === "number" && Number.isFinite(part))) {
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
    if (parts.length === 1 && parts[0] !== undefined) {
      return parts[0];
    }
    return parts;
  }

  private number(prop: string, value: unknown): Bindable<number> {
    if (typeof value === "number" && Number.isFinite(value)) {
      return value;
    }
    if (bindingOf(value) !== undefined || formattedOf(value) !== undefined) {
      return this.plainBinding(prop, value) ?? 0;
    }
    this.problem(`${prop} takes a finite number or a binding`);
    return 0;
  }

  private numbers(prop: string, value: unknown): Bindable<number[]> {
    if (Array.isArray(value)) {
      if (!value.every((n) => typeof n === "number" && Number.isFinite(n))) {
        this.problem(`${prop} takes finite numbers`);
        return [];
      }
      return value as number[];
    }
    if (bindingOf(value) !== undefined || formattedOf(value) !== undefined) {
      return this.plainBinding(prop, value) ?? [];
    }
    this.problem(`${prop} takes a list of numbers or a binding`);
    return [];
  }

  private strings(prop: string, value: unknown, bindable: boolean): Bindable<string[]> {
    if (Array.isArray(value) && value.every((s) => typeof s === "string")) {
      return value as string[];
    }
    if (bindable && bindingOf(value) !== undefined) {
      return this.plainBinding(prop, value) ?? [];
    }
    this.problem(`${prop} takes a list of strings${bindable ? " or a binding" : ""}`);
    return [];
  }

  private integer(prop: string, value: unknown): number {
    if (typeof value === "number" && Number.isInteger(value)) {
      return value;
    }
    this.problem(`${prop} takes a whole number${bindingOf(value) === undefined ? "" : ", not a binding"}`);
    return 0;
  }

  private literal(prop: string, value: unknown): string {
    if (typeof value === "string") {
      return value;
    }
    this.problem(`${prop} takes a string${bindingOf(value) === undefined ? "" : ", not a binding"}`);
    return "";
  }

  private format(prop: string, value: unknown, allowed: RegExp): Format {
    if (typeof value === "string" && allowed.test(value)) {
      return value as Format;
    }
    this.problem(`${prop} must match ${allowed.source}`);
    return "integer";
  }

  private choice<T extends string, D extends T | undefined>(
    prop: string,
    value: unknown,
    allowed: readonly T[],
    fallback: D,
  ): T {
    if (value === undefined && fallback !== undefined) {
      return fallback;
    }
    if (typeof value === "string" && (allowed as readonly string[]).includes(value)) {
      return value as T;
    }
    this.problem(
      `${prop} takes one of ${allowed.join(", ")}${bindingOf(value) === undefined ? "" : ", not a binding"}`,
    );
    return allowed[0] as T;
  }

  /** The element's `key`, unique in the layout. */
  private key(element: Element, required: boolean): string {
    if (typeof element.key !== "string") {
      if (required || element.key !== undefined) {
        this.problem(`<${componentName(element.type)}> needs a key, a string`);
      }
      return "";
    }
    if (this.controls !== undefined && !KEY.test(element.key)) {
      this.problem(
        `key ${JSON.stringify(element.key)} of <${componentName(element.type)}>: a key is 1 to 64 characters of a-z, 0-9, '_', '.', '-'`,
      );
    }
    return this.claim(element.key);
  }

  private claim(key: string): string {
    if (this.keys.has(key)) {
      this.problem(`key ${JSON.stringify(key)} is used twice: give each control and row its own key`);
    }
    this.keys.add(key);
    return key;
  }
}

function checkDefinition(definition: WidgetDefinition, problem: (message: string) => void): SizeClass[] {
  const known = ["id", "title", "placements", "default_placement", "data", "config", "multiple", "pause_when_hidden"];
  for (const field of Object.keys(definition)) {
    if (!known.includes(field)) {
      problem(`a widget has no field ${field}`);
    }
  }
  if (typeof definition.title !== "string" || [...definition.title].length < 1 || [...definition.title].length > 48) {
    problem("title must be 1 to 48 characters");
  }
  const sizes: SizeClass[] = [];
  const placements = definition.placements;
  if (typeof placements !== "object" || placements === null || Object.keys(placements).length === 0) {
    problem("placements must name at least one placement with its sizes");
    return sizes;
  }
  for (const [name, entry] of Object.entries(placements)) {
    const list: unknown = entry?.sizes;
    if (!Array.isArray(list) || list.length === 0) {
      problem(`placement ${name} needs sizes`);
      continue;
    }
    for (const size of list) {
      if (!(SIZE_CLASSES as readonly unknown[]).includes(size)) {
        problem(`unknown size ${JSON.stringify(size)} in placement ${name}: use ${SIZE_CLASSES.join(", ")}`);
      } else if (!sizes.includes(size as SizeClass)) {
        sizes.push(size as SizeClass);
      }
    }
  }
  const preferred = definition.default_placement;
  if (preferred !== undefined && !placements[preferred.placement]?.sizes.includes(preferred.size)) {
    problem("default_placement must name one of the widget's placements and sizes");
  }
  if (definition.data !== undefined && !CONTRIBUTION_ID.test(definition.data)) {
    problem("data must be the id of a data source: [a-z0-9_-], 1 to 32 characters");
  }
  if (definition.config !== undefined && (typeof definition.config !== "string" || !definition.config.endsWith(".json"))) {
    problem("config must be the path of a JSON schema in the package");
  }
  for (const flag of ["multiple", "pause_when_hidden"] as const) {
    if (definition[flag] !== undefined && typeof definition[flag] !== "boolean") {
      problem(`${flag} must be true or false`);
    }
  }
  return sizes;
}

function compileWidget(widget: Widget, skip: readonly string[]): Outcome {
  const definition = widget.definition;
  const at = locate(widget.stack, skip);
  const id = typeof definition?.id === "string" && CONTRIBUTION_ID.test(definition.id) ? definition.id : undefined;
  const problems: Problem[] = [];
  if (id === undefined) {
    problems.push({ message: "a widget id must be 1 to 32 characters of [a-z0-9_-]", at });
    return { kind: "errors", id, problems };
  }
  const sizes = checkDefinition(definition, (message) => problems.push({ message: `widget ${id}: ${message}`, at }));
  const definitionProblems = problems.length;
  const layouts: Record<string, WidgetNode> = {};
  let logic: { what: string; at: Place | undefined } | undefined;
  const seen = new Set<string>();
  for (const size of sizes) {
    const compiler = new Compiler(definition, skip);
    let layout: WidgetNode | undefined;
    try {
      const data = makeBinding({ root: "data", path: [], depth: 0 });
      const config = makeBinding({ root: "config", path: [], depth: 0 });
      layout = compiler.root(widget.render({ data, config, size } as never));
    } catch (error) {
      compiler.caught(error);
    }
    logic ??= compiler.logic;
    // A mistake outside size-dependent code shows in every size: report it once.
    for (const p of compiler.problems) {
      const key = `${p.message}@${JSON.stringify(p.at)}`;
      if (!seen.has(key)) {
        seen.add(key);
        problems.push({ message: `widget ${id}: ${p.message}`, at: p.at ?? at });
      }
    }
    if (layout !== undefined) {
      layouts[size] = layout;
    }
  }
  if (logic !== undefined) {
    // Its renders need the runtime, so only the definition's mistakes count.
    if (definitionProblems > 0) {
      return { kind: "errors", id, problems: problems.slice(0, definitionProblems) };
    }
    return { kind: "logic", id, what: logic.what, at: logic.at ?? at, file: widgetFile(id, definition, {}, true) };
  }
  if (problems.length > 0) {
    return { kind: "errors", id, problems };
  }
  return { kind: "widget", id, file: widgetFile(id, definition, layouts, false) };
}

function widgetFile(id: string, definition: WidgetDefinition, layouts: Record<string, WidgetNode>, logic: boolean): WidgetFile {
  return {
    id,
    title: definition.title,
    placements: Object.fromEntries(
      Object.entries(definition.placements).map(([name, entry]) => [name, { sizes: [...entry.sizes] }]),
    ),
    ...(definition.default_placement === undefined
      ? {}
      : { default_placement: { placement: definition.default_placement.placement, size: definition.default_placement.size } }),
    layouts,
    ...(definition.data === undefined ? {} : { data: definition.data }),
    ...(definition.config === undefined ? {} : { config: definition.config }),
    logic,
    ...(definition.multiple === undefined ? {} : { multiple: definition.multiple }),
    ...(definition.pause_when_hidden === undefined ? {} : { pause_when_hidden: definition.pause_when_hidden }),
  };
}

/**
 * The tree of a logic widget from what `render` returns, built from plain values, with
 * each control recorded under its key in `controls`. Throws a `BuildError` naming
 * every problem: a tree with problems is never sent.
 */
export function logicTree(
  definition: WidgetDefinition,
  render: () => unknown,
  controls: Map<string, Control>,
): WidgetNode {
  const compiler = new Compiler(definition, [], controls);
  let tree: WidgetNode | undefined;
  try {
    tree = compiler.root(render());
  } catch (error) {
    compiler.caught(error);
  }
  if (tree === undefined || compiler.problems.length > 0) {
    const problems = compiler.problems.map((p) =>
      p.at === undefined ? p.message : `${p.message} (${p.at.file}:${p.at.line}:${p.at.column})`,
    );
    throw new BuildError(`widget ${definition.id}: ${problems.join("; ") || "renders nothing"}`);
  }
  return tree;
}

/** Props each layout component takes besides `children`, by node kind. */
const LAYOUT_PROPS: Record<string, readonly string[]> = {
  top_bar: ["height"],
  sidebar: ["width"],
  placement: ["id"],
};

/** Layout nodes without children. */
const LAYOUT_LEAVES = new Set([
  "page", "dock", "tab_list", "omnibox", "nav_buttons", "workspaces", "footer", "downloads",
  "spacer", "placement",
]);

/**
 * Compiles a layout: the elements its function returns into the browser's layout tree.
 * It checks what only the source can show (components that are not the layout's,
 * unknown props, sizes that are not whole numbers, tests of anything but the layout
 * settings and their values); the rules of the whole tree in every combination of
 * settings are the browser's to check, when the theme loads.
 */
class LayoutCompiler {
  readonly problems: Problem[] = [];
  private at: Source | undefined;
  private readonly skip: readonly string[];

  constructor(skip: readonly string[]) {
    this.skip = skip;
  }

  problem(message: string, at: Place | undefined = place(this.at)): void {
    this.problems.push({ message, at });
  }

  /** Records an exception from the author's code. */
  caught(error: unknown): void {
    if (error instanceof NeedsLogic) {
      this.problem(
        `a layout runs no code: ${error.what} cannot be used in one`,
        place(error.source) ?? locate(error.stack, this.skip) ?? place(this.at),
      );
    } else if (error instanceof BuildError) {
      this.problem(error.message, place(error.source) ?? locate(error.stack, this.skip) ?? place(this.at));
    } else if (error instanceof Error) {
      this.problem(`${error.name}: ${error.message}`, locate(error.stack, this.skip) ?? place(this.at));
    } else {
      this.problem("the layout threw a value that is not an error", place(this.at));
    }
  }

  root(value: unknown): LayoutNode | undefined {
    return this.single(value, "a layout");
  }

  /** Flattens children: arrays, fragments and the author's own components. */
  private expand(value: unknown, out: unknown[]): void {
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
      } else if (componentName(value.type) !== undefined) {
        out.push(value);
      } else if (typeof value.type === "string") {
        this.problem(`<${value.type}> is not a layout component: a layout has no HTML or SVG`);
      } else if (typeof value.type === "function" && bindingOf(value.type) === undefined) {
        try {
          this.expand((value.type as (props: unknown) => unknown)({ ...value.props }), out);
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

  private nodes(value: unknown): LayoutNode[] {
    const entries: unknown[] = [];
    this.expand(value, entries);
    const nodes: LayoutNode[] = [];
    for (const entry of entries) {
      if (isElement(entry)) {
        const outer = this.at;
        this.at = entry.source ?? outer;
        try {
          const node = this.build(entry);
          nodes.push(...(node === undefined ? [] : Array.isArray(node) ? node : [node]));
        } catch (error) {
          this.caught(error);
        } finally {
          this.at = outer;
        }
      } else {
        this.problem("text, a number or a binding in a layout: a layout holds only its components");
      }
    }
    return nodes;
  }

  /** Exactly one node, as the root and the branches of <Show> and <Match> need. */
  private single(value: unknown, what: string): LayoutNode | undefined {
    const before = this.problems.length;
    const nodes = this.nodes(value);
    if (nodes.length !== 1) {
      if (this.problems.length === before) {
        this.problem(
          nodes.length === 0
            ? `${what} renders nothing: it must be one element`
            : `${what} must be one element, not ${nodes.length}`,
        );
      }
      return undefined;
    }
    return nodes[0];
  }

  private build(element: Element): LayoutNode | LayoutNode[] | undefined {
    const p = element.props;
    if (element.type === Show) {
      return this.show(p);
    }
    if (element.type === Switch) {
      return this.switch(p);
    }
    if (element.type === Match) {
      this.problem("<Match> stands only in a <Switch>");
      return undefined;
    }
    const kind = LAYOUT_KINDS.get(element.type);
    const name = componentName(element.type) ?? "";
    if (kind === undefined) {
      this.problem(`<${name}> is not a layout component: a layout holds regions and the browser's pieces`);
      return undefined;
    }
    let refused = false;
    for (const prop of Object.keys(p)) {
      if (prop === "children") {
        if (LAYOUT_LEAVES.has(kind) && !isNothing(p[prop]) && !(Array.isArray(p[prop]) && (p[prop] as unknown[]).length === 0)) {
          this.problem(`<${name}> takes no children`);
          refused = true;
        }
      } else if (prop in REFUSED) {
        this.problem(`<${name}> has no ${prop}: ${REFUSED[prop]}`);
        refused = true;
      } else if (!(LAYOUT_PROPS[kind] ?? []).includes(prop)) {
        this.problem(`<${name}> has no prop ${prop}`);
        refused = true;
      }
    }
    if (refused) {
      return undefined;
    }
    switch (kind) {
      case "top_bar":
        return { kind, height: this.size(name, "height", p["height"]), children: this.nodes(p["children"]) };
      case "sidebar":
        return { kind, width: this.size(name, "width", p["width"]), children: this.nodes(p["children"]) };
      case "window":
      case "row":
      case "column":
        return { kind, children: this.nodes(p["children"]) };
      case "placement":
        if (typeof p["id"] !== "string") {
          this.problem("<Placement> takes an id, the name of a placement such as \"sidebar.top\"");
          return undefined;
        }
        return { kind, id: p["id"] };
      default:
        return { kind } as LayoutNode;
    }
  }

  /** A size in DIP: a whole number written in the source. */
  private size(name: string, prop: string, value: unknown): number {
    if (typeof value !== "number" || !Number.isInteger(value)) {
      this.problem(`<${name}> takes ${prop}, a whole number of DIP`);
      return 0;
    }
    return value;
  }

  private show(p: Readonly<Record<string, unknown>>): LayoutNode | LayoutNode[] | undefined {
    for (const prop of Object.keys(p)) {
      if (!["when", "children", "fallback"].includes(prop)) {
        this.problem(`<Show> has no prop ${prop}`);
      }
    }
    if (typeof p["when"] === "boolean") {
      return this.nodes(p["when"] ? p["children"] : p["fallback"]);
    }
    const test = this.test(p["when"], "<Show>");
    const then = this.single(p["children"], "the children of <Show>");
    const otherwise = isNothing(p["fallback"]) ? undefined : this.single(p["fallback"], "the fallback of <Show>");
    if (test === undefined || then === undefined) {
      return undefined;
    }
    return otherwise === undefined ? { kind: "when", test, then } : { kind: "when", test, then, else: otherwise };
  }

  private switch(p: Readonly<Record<string, unknown>>): LayoutNode[] | undefined {
    const entries: unknown[] = [];
    this.expand(p["children"], entries);
    const matches: Element[] = [];
    for (const entry of entries) {
      if (isElement(entry) && entry.type === Match) {
        matches.push(entry);
      } else {
        this.problem("a <Switch> holds only <Match> elements");
      }
    }
    // The first match that holds wins: build from the last, each test wrapping the rest.
    let rest: LayoutNode[] = isNothing(p["fallback"]) ? [] : this.nodes(p["fallback"]);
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
            rest = this.nodes(match.props["children"]);
          }
          continue;
        }
        const test = this.test(when, "<Match>");
        const then = this.single(match.props["children"], "the children of <Match>");
        if (test === undefined || then === undefined) {
          continue;
        }
        if (rest.length > 1) {
          this.problem("the rest of a <Switch> must be one element");
          continue;
        }
        const node: LayoutNode = rest[0] === undefined ? { kind: "when", test, then } : { kind: "when", test, then, else: rest[0] };
        rest = [node];
      } finally {
        this.at = outer;
      }
    }
    return rest;
  }

  /** The test of a <Show> or <Match>: `eq` or `ne` on a layout setting and one of its values. */
  private test(when: unknown, what: string): LayoutTest | undefined {
    const condition: Condition | undefined = conditionOf(when);
    const state = condition?.binding ?? bindingOf(when);
    if (state === undefined) {
      this.problem(`${what} when takes a test of a layout setting (eq, ne), settings.compact or a boolean`);
      return undefined;
    }
    const bind = "/" + [state.root, ...state.path].map(token).join("/");
    const values = LAYOUT_BINDINGS[bind];
    if ((state.root !== "settings" && state.root !== "window") || values === undefined) {
      this.problem(
        `${describe(state)} is not a setting a layout can read; use settings.address_bar, settings.sidebar_side, ` +
          "settings.compact, settings.dock_side or window.width",
      );
      return undefined;
    }
    if (condition === undefined || condition.op === "exists") {
      // A bare binding tests a switch for being on.
      if (bind === "/settings/compact") {
        return { bind, op: "eq", value: true };
      }
      this.problem(`${what} when tests ${describe(state)} with eq or ne and one of its values`);
      return undefined;
    }
    if (condition.op !== "eq" && condition.op !== "ne") {
      this.problem(`a layout tests settings with eq or ne, not ${condition.op}`);
      return undefined;
    }
    if (!values.includes(condition.value as string | boolean)) {
      this.problem(
        `${describe(state)} cannot be ${JSON.stringify(condition.value)}; it is one of ${values.map((v) => JSON.stringify(v)).join(", ")}`,
      );
      return undefined;
    }
    return { bind, op: condition.op, value: condition.value as string | boolean };
  }
}

function compileLayout(layout: ThemeLayout, skip: readonly string[]): Outcome {
  const at = locate(layout.stack, skip);
  const id = typeof layout.id === "string" && CONTRIBUTION_ID.test(layout.id) ? layout.id : undefined;
  if (id === undefined) {
    return { kind: "errors", id, problems: [{ message: "a layout id must be 1 to 32 characters of [a-z0-9_-]", at }] };
  }
  const compiler = new LayoutCompiler(skip);
  let root: LayoutNode | undefined;
  try {
    root = compiler.root(layout.render(layoutContext()));
  } catch (error) {
    compiler.caught(error);
  }
  if (root !== undefined && root.kind !== "window" && compiler.problems.length === 0) {
    compiler.problem("a layout starts with <Window>", at);
  }
  if (compiler.problems.length > 0 || root === undefined) {
    return {
      kind: "errors",
      id,
      problems: compiler.problems.map((p) => ({ message: `layout ${id}: ${p.message}`, at: p.at ?? at })),
    };
  }
  return { kind: "layout", id, file: root };
}

/**
 * Compiles every widget and layout a module exports. `skip` lists path prefixes (the
 * SDK's own sources, the bundle) that are never reported as the place of an error.
 */
export function compileModule(module: Readonly<Record<string, unknown>>, skip: readonly string[]): Outcome[] {
  const outcomes: Outcome[] = [];
  for (const value of Object.values(module)) {
    if (isWidget(value)) {
      outcomes.push(compileWidget(value, skip));
    } else if (isLayout(value)) {
      outcomes.push(compileLayout(value, skip));
    }
  }
  if (outcomes.length === 0) {
    outcomes.push({
      kind: "errors",
      id: undefined,
      problems: [{ message: "the file exports no widget or layout", at: undefined }],
    });
  }
  return outcomes;
}
