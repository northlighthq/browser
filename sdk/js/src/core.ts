// What JSX evaluates to at build time: elements, bindings that stand for values the
// browser fills in later, the tests of <Show>, the errors of a build and the hooks of
// logic widgets.
//
// A static widget is run once per size, at build time, with `data` and `config` as
// proxies. Reading a field of a proxy gives another proxy that remembers the path; the
// build turns it into a binding pointer. Anything that would need the value itself
// (arithmetic, comparisons, string building, method calls) cannot work without the
// value and fails the build at the place it happens.

import type { Format } from "./wire.ts";

/** Where an element was written, as the JSX transform reports it. */
export interface Source {
  fileName: string;
  lineNumber: number;
  columnNumber: number;
}

export const ELEMENT: unique symbol = Symbol("element");
export const COMPONENT: unique symbol = Symbol("component");
const FORMATTED: unique symbol = Symbol("formatted");
const CONDITION: unique symbol = Symbol("condition");
const BOUND: unique symbol = Symbol("bound");

/** An element written in JSX. */
export interface Element {
  readonly [ELEMENT]: true;
  readonly type: unknown;
  readonly props: Readonly<Record<string, unknown>>;
  readonly key: unknown;
  readonly source: Source | undefined;
}

export function createElement(
  type: unknown,
  props: Record<string, unknown> | null,
  key: unknown,
  source: Source | undefined,
): Element {
  return { [ELEMENT]: true, type, props: props ?? {}, key, source };
}

export function isElement(value: unknown): value is Element {
  return typeof value === "object" && value !== null && ELEMENT in value;
}

/** Groups children without a node of its own. */
export function Fragment(props: { children?: unknown }): unknown {
  return props.children;
}

/**
 * A value of type `T` that the browser fills in from the widget's data, its
 * configuration or the current <For> item. Fields of a bound object are bound too.
 * It cannot be computed with: `===`, `>`, `+` and method calls are type errors (or
 * build errors where TypeScript allows them).
 */
export type Bound<T> = { readonly [BOUND]: T } & (0 extends 1 & T
  ? { readonly [field: string]: Bound<any> }
  : T extends readonly (infer E)[]
    ? { readonly [index: number]: Bound<E> }
    : T extends object
      ? { readonly [K in keyof T]-?: Bound<T[K]> }
      : unknown);

/** A binding that may be missing (rendered as an em dash). */
export type BoundTo<T> = Bound<T | null | undefined>;

export type Root = "data" | "config" | "item" | "settings" | "window";

/** What a binding proxy stands for. */
export interface BindingState {
  root: Root;
  path: string[];
  /** For `item`: how many <For> enclose the one whose item this is (1 for the outermost). */
  depth: number;
}

const states = new WeakMap<object, BindingState>();

/** The state of a binding proxy, or `undefined` for anything else. */
export function bindingOf(value: unknown): BindingState | undefined {
  if ((typeof value === "function" || typeof value === "object") && value !== null) {
    return states.get(value);
  }
  return undefined;
}

/** How a binding reads in messages: `data.forecast[0].max`. */
export function describe(state: BindingState): string {
  let text = state.root;
  for (const token of state.path) {
    text += /^(0|[1-9][0-9]*)$/.test(token) ? `[${token}]` : `.${token}`;
  }
  return text;
}

/** An error in the widget's source, reported with the place it was made. */
export class BuildError extends Error {
  readonly source: Source | undefined;

  constructor(message: string, source?: Source) {
    super(message);
    this.name = "BuildError";
    this.source = source;
  }
}

/** The widget uses something only a logic widget can (a hook or an event handler). */
export class NeedsLogic extends Error {
  readonly what: string;
  readonly source: Source | undefined;

  constructor(what: string, source?: Source) {
    super(`${what} needs logic`);
    this.name = "NeedsLogic";
    this.what = what;
    this.source = source;
  }
}

function misuse(state: BindingState, what: string, hint: string): never {
  throw new BuildError(
    `${describe(state)} is a binding, filled in by the browser: a static widget cannot ${what} it; ${hint}`,
  );
}

export function makeBinding(state: BindingState): unknown {
  // A function target lets the `apply` trap catch method calls such as `.map()`.
  const proxy: object = new Proxy(function binding() {}, {
    get(_target, field) {
      if (field === Symbol.toPrimitive) {
        return () =>
          misuse(
            state,
            "compute with",
            "arithmetic, comparisons and string building need the value. Put bindings in text " +
              "as children, format them with format(), and test them with <Show when={...}> " +
              "and eq, ne, lt, gt",
          );
      }
      if (field === Symbol.iterator) {
        return () => misuse(state, "iterate over", "repeat with <For each={...}>");
      }
      if (typeof field === "symbol") {
        return undefined;
      }
      return makeBinding({ ...state, path: [...state.path, field] });
    },
    apply() {
      return misuse(
        state,
        "call",
        "method calls need the value. Repeat a list with <For each={...}>, format a value " +
          "with format()",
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
    },
  });
  states.set(proxy, state);
  return proxy;
}

/** A binding written with a format, made by `format()`. */
export interface Formatted {
  readonly [FORMATTED]: true;
  readonly binding: BindingState;
  readonly format: Format;
}

export function formattedOf(value: unknown): Formatted | undefined {
  return typeof value === "object" && value !== null && FORMATTED in value
    ? (value as Formatted)
    : undefined;
}

/**
 * `value`, written by the browser in the interface's locale: `integer`,
 * `decimal:<0-6>`, `percent` (0.5 is 50 %), `bytes`, or for times (milliseconds since
 * the Unix epoch) `relative`, `clock`, `date`. Use it as a text child or prop.
 */
export function format(value: BoundTo<number>, how: Format): Formatted {
  const binding = bindingOf(value);
  if (binding === undefined) {
    throw new BuildError("format() takes a binding (a field of data, config or a <For> item)");
  }
  if (!/^(integer|percent|bytes|decimal:[0-6]|relative|clock|date)$/.test(String(how))) {
    throw new BuildError(
      `unknown format ${JSON.stringify(how)}: use integer, decimal:<0-6>, percent, bytes, ` +
        "relative, clock or date",
    );
  }
  return { [FORMATTED]: true, binding, format: how };
}

/** The test of a <Show> or <Match>, made by `eq`, `ne`, `lt`, `gt` or `exists`. */
export interface Condition {
  readonly [CONDITION]: true;
  readonly binding: BindingState;
  readonly op: "exists" | "eq" | "ne" | "lt" | "gt";
  readonly value: string | number | boolean | undefined;
}

export function conditionOf(value: unknown): Condition | undefined {
  return typeof value === "object" && value !== null && CONDITION in value
    ? (value as Condition)
    : undefined;
}

function condition(
  op: Condition["op"],
  bound: unknown,
  value: string | number | boolean | undefined,
): Condition {
  const binding = bindingOf(bound);
  if (binding === undefined) {
    throw new BuildError(`${op}() takes a binding as its first argument`);
  }
  const fits =
    op === "exists"
      ? value === undefined
      : op === "lt" || op === "gt"
        ? typeof value === "number" && Number.isFinite(value)
        : typeof value === "boolean" ||
          typeof value === "string" ||
          (typeof value === "number" && Number.isFinite(value));
  if (!fits) {
    throw new BuildError(
      `${op}() compares with ${op === "lt" || op === "gt" ? "a finite number" : "a string, finite number or boolean"}`,
    );
  }
  return { [CONDITION]: true, binding, op, value };
}

type Comparable = string | number | boolean;

/** The value is present and not `null` (what `<Show when={binding}>` tests). */
export function exists(value: Bound<unknown>): Condition {
  return condition("exists", value, undefined);
}
/** The value equals `literal`. */
export function eq<T extends Comparable>(value: BoundTo<T>, literal: T): Condition {
  return condition("eq", value, literal);
}
/** The value is missing or differs from `literal`. */
export function ne<T extends Comparable>(value: BoundTo<T>, literal: T): Condition {
  return condition("ne", value, literal);
}
/** The value is a number below `limit`. */
export function lt(value: BoundTo<number>, limit: number): Condition {
  return condition("lt", value, limit);
}
/** The value is a number above `limit`. */
export function gt(value: BoundTo<number>, limit: number): Condition {
  return condition("gt", value, limit);
}

// Hooks belong to logic widgets, which run in the plugin host. While the logic runtime
// renders a widget copy (`logic.ts`), the hooks are that copy's; anywhere else, as in
// a static build, a hook reports the widget as a logic widget.

/** The hooks of the widget copy the logic runtime is rendering. */
export interface Hooks {
  useState<T>(initial: T): [T, SetState<T>];
  useEffect(effect: () => void | (() => void), deps: readonly unknown[] | undefined): void;
  useData<T>(source: string): T | undefined;
  useConfig<T>(): T;
  useStorage<T>(key: string): [T | undefined, (next: T) => void];
  useInterval(callback: () => void, ms: number): void;
  useEvent(kind: string, handler: (event: any) => void): void;
  useGrants(): readonly string[];
  useMenu(): MenuOpener;
}

/** What a control's handler gets besides its value: the use's gesture token, which
 * opens a modal or a menu within 2 s, once. */
export interface Use {
  gesture: string;
}

/** An entry of a plugin menu; `onChoose` runs when the user chooses it. */
export interface MenuEntry {
  key: string;
  title: string;
  checked?: boolean;
  disabled?: boolean;
  onChoose?: (use: Use) => void | Promise<void>;
}

/** Opens a menu at control `anchor` of the copy being rendered, during a gesture. */
export type MenuOpener = (anchor: string, entries: readonly MenuEntry[], use: Use) => Promise<void>;

let hooks: Hooks | undefined;

/** Runs `render` with `current` as the hooks, then restores the ones before. */
export function withHooks<T>(current: Hooks, render: () => T): T {
  const outer = hooks;
  hooks = current;
  try {
    return render();
  } finally {
    hooks = outer;
  }
}

function active(name: string): Hooks {
  if (hooks === undefined) {
    throw new NeedsLogic(name);
  }
  return hooks;
}

/** A value kept across renders of the widget copy; setting it renders the copy again. */
/**
 * Sets a piece of state: to `next`, or to what `next` returns for the current value. The
 * function form counts every call when several run before the next render, as the
 * handlers of one batch of events do.
 */
export type SetState<T> = (next: T | ((current: T) => T)) => void;

export function useState<T>(initial: T): [T, SetState<T>] {
  return active("useState").useState(initial);
}
/**
 * Runs `effect` after the copy's tree was sent: after the first render, then whenever
 * one of `deps` changed (after every render without `deps`). The function it returns
 * runs before the next run and when the copy is removed.
 */
export function useEffect(effect: () => void | (() => void), deps?: readonly unknown[]): void {
  active("useEffect").useEffect(effect, deps);
}
/** The body of the last successful delivery of the plugin's data source `source`. */
export function useData<T = any>(source: string): T | undefined {
  return active("useData").useData<T>(source);
}
/** The plugin's configuration values. */
export function useConfig<T = any>(): T {
  return active("useConfig").useConfig<T>();
}
/**
 * A value of the plugin's own storage: `undefined` until the browser answered, and
 * when nothing is stored under `key`. Setting it renders the copy again and stores the
 * value.
 */
export function useStorage<T>(key: string): [T | undefined, (next: T) => void] {
  return active("useStorage").useStorage<T>(key);
}
/**
 * Calls `callback` every `ms` milliseconds (at least 1,000) while the copy is shown,
 * through a browser timer; the callback of the latest render is the one called.
 */
export function useInterval(callback: () => void, ms: number): void {
  active("useInterval").useInterval(callback, ms);
}
/**
 * Calls `handler` with each event of `kind` the plugin receives (it must subscribe to
 * the kind in its manifest, and hold the capability the kind needs); the handler of
 * the latest render is the one called. The runtime acknowledges each batch after its
 * handlers ran.
 */
export function useEvent(kind: string, handler: (event: any) => void): void {
  active("useEvent").useEvent(kind, handler);
}
/** The capabilities granted to the plugin now; the copy renders again when they change. */
export function useGrants(): readonly string[] {
  return active("useGrants").useGrants();
}
/** A function that opens a menu at one of the copy's controls (`menu_open`). */
export function useMenu(): MenuOpener {
  return active("useMenu").useMenu();
}

