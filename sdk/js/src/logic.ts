// The logic runtime (ADR 0030): runs logic widgets as a plugin's JavaScript logic in
// the plugin host (docs/plugins/host-api.md, section 1.1). It renders each placed copy
// of each widget with that copy's hooks, sends its first tree with `widget_render` and
// later ones as keyed patches (`widget_patch`), calls the handler of the control a
// `component_action` names, and turns requests into promises that `reply` deliveries
// settle. A plugin's module exports what `logic()` returns:
//
//   export const { start, handle } = logic([counter]);
//
// It runs in QuickJS-ng without anything of the web or Node: no `setTimeout` (intervals
// are browser timers), no `console` (`log` writes the host's log), no `queueMicrotask`
// (renders that state changes ask for are batched in a promise job, which the host
// runs before the invocation ends).

import { withHooks, type Hooks, type MenuEntry, type SetState, type Use } from "./core.ts";
import { logicTree, type Control } from "./compile.ts";
import { diff } from "./patch.ts";
import { isWidget, type Widget } from "./widget.ts";
import type {
  CallResult,
  CommandContext,
  Delivery,
  LogLevel,
  Method,
  PluginRequest,
  Response,
  SizeClass,
  Start,
  SuggestionRow,
  WidgetNode,
} from "./wire.ts";

/** What the plugin host provides as the global `nl` (host-api, section 1.1). */
export interface Host {
  send(json: string, body?: Uint8Array): number;
  log(level: number, text: string): void;
}

/** The exports of a plugin's module. */
export interface Plugin {
  start(json: string): void;
  handle(json: string, data?: Uint8Array): void;
}

/** A successful answer: the response and, for a fetch, the body's bytes. */
export interface Answer {
  response: Response;
  data: Uint8Array | undefined;
}

/**
 * A request that failed, with the protocol's code (ipc, section 4.4): 403 when the
 * capability is not granted, 400, 413 or 429 when the host refused to send it.
 */
export class RequestError extends Error {
  readonly code: number;
  readonly detail: string;

  constructor(code: number, detail: string) {
    super(`${code}: ${detail}`);
    this.name = "RequestError";
    this.code = code;
    this.detail = detail;
  }
}

const LEVELS: Record<LogLevel, number> = { debug: 0, info: 1, warn: 2, error: 3 };

/** What the host's immediate refusals of `nl.send` mean (host-api, section 1). */
const REFUSALS: Record<number, string> = {
  400: "the host could not parse the request",
  413: "the request or its body is too large",
  429: "too many calls are outstanding",
};

/** The shortest interval a browser timer accepts (`ipc::limits::MIN_TIMER_MS`). */
const MIN_INTERVAL_MS = 1000;

type Slot =
  | { kind: "state"; value: unknown; set: SetState<unknown> }
  | { kind: "effect"; deps: readonly unknown[] | undefined; cleanup: (() => void) | undefined }
  | { kind: "interval"; timer: string; ms: number; callback: () => void; armed: number | undefined }
  | { kind: "event"; event: string; handler: (event: any) => void }
  | { kind: "storage"; key: string; value: unknown; set: (next: unknown) => void };

/** A modal the plugin opened: its controls and what to call when it closes. */
interface Modal {
  controls: Map<string, Control>;
  onClose: ModalOptions["onClose"];
}

/** How a modal opens: its size, and the gesture of the control's use that opens it. */
export interface ModalOptions {
  size?: "small" | "medium" | "large";
  use: Use;
  /** Called when the modal closes for any reason but `closeModal`. */
  onClose?: (reason: "action" | "dismissed" | "replaced") => void;
}

/** One placed copy of a widget, with its hooks and the last tree sent for it. */
interface Copy {
  readonly widget: Widget;
  readonly key: string;
  size: SizeClass;
  readonly slots: Slot[];
  rendered: boolean;
  /** The tree the browser holds, or `undefined` when the next one must be sent whole. */
  tree: WidgetNode | undefined;
  controls: Map<string, Control>;
  /** The entries of the menu the copy opened last, by key. */
  menu: Map<string, MenuEntry>;
  shown: boolean;
  removed: boolean;
}

function describe(error: unknown): string {
  return error instanceof Error ? `${error.name}: ${error.message}` : String(error);
}

function changed(before: readonly unknown[] | undefined, after: readonly unknown[] | undefined): boolean {
  return (
    before === undefined ||
    after === undefined ||
    before.length !== after.length ||
    before.some((value, i) => !Object.is(value, after[i]))
  );
}

class Runtime {
  private readonly host: Host;
  private readonly widgets = new Map<string, Widget>();
  private readonly copies = new Map<string, Copy>();
  private readonly calls = new Map<number, { resolve: (answer: Answer) => void; reject: (error: unknown) => void }>();
  private readonly timers = new Map<string, { copy: Copy; slot: Extract<Slot, { kind: "interval" }> }>();
  private readonly data = new Map<string, unknown>();
  private readonly dirty = new Set<Copy>();
  private config: unknown = {};
  private granted: readonly string[] = [];
  private readonly modals = new Map<string, Modal>();
  private nextCall = 1;
  private nextTimer = 1;
  private scheduled = false;

  constructor(widgets: readonly Widget[], host: Host) {
    this.host = host;
    for (const widget of widgets) {
      if (!isWidget(widget)) {
        throw new TypeError("logic() takes the widgets made by widget()");
      }
      const id = widget.definition.id;
      if (this.widgets.has(id)) {
        throw new TypeError(`logic() got two widgets with the id ${JSON.stringify(id)}`);
      }
      this.widgets.set(id, widget);
    }
  }

  log(level: LogLevel, text: string): void {
    this.host.log(LEVELS[level], text);
  }

  start(json: string): void {
    const start = JSON.parse(json) as Start;
    this.config = start.config;
    this.granted = start.granted;
    for (const placed of start.widgets) {
      this.place(placed.widget, placed.instance_key, placed.size);
    }
    this.flush();
  }

  handle(json: string, data: Uint8Array | undefined): void {
    const delivery = JSON.parse(json) as Delivery;
    switch (delivery.d) {
      case "reply":
        this.reply(delivery.call, delivery.result, data);
        break;
      case "component_action":
        this.action(delivery);
        break;
      case "timer": {
        const entry = this.timers.get(delivery.timer);
        if (entry === undefined) {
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
        if (pageHandler === undefined) {
          this.log("warn", "a content script sent a message: call onPageMessage for it");
        } else {
          pageHandler({ tab: delivery.tab, frame: delivery.frame, origin: delivery.origin, data: delivery.data });
        }
        break;
      case "omnibox_input":
        if (omniboxHandler === undefined) {
          this.log("warn", "the address bar sent keyword input: call onOmniboxInput for it");
        } else {
          omniboxHandler({ input: delivery.input, text: delivery.text });
        }
        break;
      case "command": {
        const handler = commands.get(delivery.command);
        if (handler === undefined) {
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
  request(request: PluginRequest, body?: Uint8Array): Promise<Answer> {
    const call = this.nextCall;
    this.nextCall = call >= 0xffff_ffff ? 1 : call + 1;
    const json = JSON.stringify({ call, request });
    // Without a body, `nl.send` gets one argument: its second takes only bytes.
    const code = body === undefined ? this.host.send(json) : this.host.send(json, body);
    if (code !== 0) {
      return Promise.reject(new RequestError(code, REFUSALS[code] ?? "the host refused the request"));
    }
    return new Promise((resolve, reject) => this.calls.set(call, { resolve, reject }));
  }

  private reply(call: number, result: CallResult, data: Uint8Array | undefined): void {
    const pending = this.calls.get(call);
    if (pending === undefined) {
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
  private events(batch: number, events: readonly { kind: string }[]): void {
    for (const event of events) {
      for (const copy of [...this.copies.values()]) {
        for (const slot of copy.slots) {
          if (slot.kind === "event" && slot.event === event.kind) {
            try {
              slot.handler(event);
            } catch (error) {
              this.log("error", `the ${event.kind} handler of widget ${copy.widget.definition.id}: ${describe(error)}`);
            }
          }
        }
      }
    }
    this.request({ req: "ack", batch }).catch((error: unknown) => this.log("error", `ack of batch ${batch}: ${describe(error)}`));
  }

  /** Opens modal `key` with the tree `render` returns (`modal_open`). */
  openModal(key: string, render: () => unknown, options: ModalOptions): Promise<void> {
    const controls = new Map<string, Control>();
    const tree = this.modalTree(key, render, controls);
    this.modals.set(key, { controls, onClose: options.onClose });
    return done(this.request({ req: "modal_open", modal: key, tree, size: options.size ?? "small", gesture: options.use.gesture }));
  }

  /** Replaces modal `key`'s tree (`modal_update`). */
  updateModal(key: string, render: () => unknown): Promise<void> {
    const modal = this.modals.get(key);
    if (modal === undefined) {
      return Promise.reject(new Error(`modal ${key} is not open`));
    }
    const controls = new Map<string, Control>();
    const tree = this.modalTree(key, render, controls);
    modal.controls = controls;
    return done(this.request({ req: "modal_update", modal: key, tree }));
  }

  /** Closes modal `key` (`modal_close`); its `onClose` is not called. */
  closeModal(key: string): Promise<void> {
    this.modals.delete(key);
    return done(this.request({ req: "modal_close", modal: key }));
  }

  private modalTree(key: string, render: () => unknown, controls: Map<string, Control>): WidgetNode {
    const definition = { id: `modal ${key}`, title: key, placements: {} };
    return withHooks(this.noHooks(key), () => logicTree(definition, render, controls));
  }

  /** A modal's tree is rendered once per open or update: hooks are for widget copies. */
  private noHooks(key: string): Hooks {
    const refuse = (): never => {
      throw new Error(`modal ${key}: hooks are for widget copies; keep the modal's state in the copy that opens it`);
    };
    return {
      useState: refuse,
      useEffect: refuse,
      useData: refuse,
      useConfig: () => this.config as never,
      useStorage: refuse,
      useInterval: refuse,
      useEvent: refuse,
      useGrants: () => this.granted,
      useMenu: refuse,
    };
  }

  private place(id: string, key: string, size: SizeClass): void {
    const widget = this.widgets.get(id);
    if (widget === undefined) {
      this.log("warn", `copy ${key} of widget ${id}, which logic() was not given`);
      return;
    }
    const copy: Copy = {
      widget,
      key,
      size,
      slots: [],
      rendered: false,
      tree: undefined,
      controls: new Map(),
      menu: new Map(),
      shown: true,
      removed: false,
    };
    this.copies.set(`${id}\n${key}`, copy);
    this.dirty.add(copy);
  }

  private widgetEvent(delivery: Extract<Delivery, { d: "widget" }>): void {
    const copy = this.copies.get(`${delivery.widget}\n${delivery.instance_key}`);
    const event = delivery.event;
    if (copy === undefined) {
      if (event.kind === "resized") {
        this.place(delivery.widget, delivery.instance_key, event.size);
      } else if (event.kind === "placed") {
        // `placed` carries no size (ipc, section 4.3): the copy renders once one arrives.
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

  private remove(copy: Copy): void {
    copy.removed = true;
    this.copies.delete(`${copy.widget.definition.id}\n${copy.key}`);
    this.dirty.delete(copy);
    this.arm(copy);
    for (const slot of copy.slots) {
      if (slot.kind === "effect" && slot.cleanup !== undefined) {
        const cleanup = slot.cleanup;
        slot.cleanup = undefined;
        cleanup();
      } else if (slot.kind === "interval") {
        this.timers.delete(slot.timer);
      }
    }
  }

  private action(delivery: Extract<Delivery, { d: "component_action" }>): void {
    const use: Use = { gesture: delivery.gesture };
    if (delivery.widget === undefined) {
      const modal = delivery.modal === undefined ? undefined : this.modals.get(delivery.modal);
      const control = modal?.controls.get(delivery.key);
      if (control === undefined) {
        this.log("warn", `action ${delivery.key} of modal ${delivery.modal}, which shows no such control`);
        return;
      }
      this.call(control, delivery.value, use, delivery.key, `modal ${delivery.modal}`);
      return;
    }
    const id = delivery.widget;
    let copy: Copy | undefined;
    if (delivery.instance_key !== undefined) {
      copy = this.copies.get(`${id}\n${delivery.instance_key}`);
    } else {
      const copies = [...this.copies.values()].filter((c) => c.widget.definition.id === id);
      if (copies.length > 1) {
        this.log("error", `action ${delivery.key} of widget ${id} names no copy, and ${copies.length} are placed`);
        return;
      }
      copy = copies[0];
    }
    const entry = copy?.menu.get(delivery.key);
    if (copy !== undefined && entry !== undefined && delivery.value === "press") {
      copy.menu.clear();
      const result: unknown = entry.onChoose?.(use);
      if (result instanceof Promise) {
        result.catch((error: unknown) => this.log("error", `menu entry ${delivery.key} of widget ${id}: ${describe(error)}`));
      }
      return;
    }
    const control = copy?.controls.get(delivery.key);
    if (copy === undefined || control === undefined) {
      this.log("warn", `action ${delivery.key} of widget ${id}, which shows no such control`);
      return;
    }
    this.call(control, delivery.value, use, delivery.key, `widget ${id}`);
  }

  /** Calls the handlers of `control` for `value`, each with `use` last. */
  private call(
    control: Control,
    value: Extract<Delivery, { d: "component_action" }>["value"],
    use: Use,
    key: string,
    place: string,
  ): void {
    // The component that sends the value, and the handlers it calls in order. A text
    // field sends one `text` value (the protocol has no other), which both get.
    const [sender, calls]: [string | undefined, [string, unknown][]] =
      value === "press"
        ? ["Button", [["onPress", undefined]]]
        : "toggle" in value
          ? ["Toggle", [["onChange", value.toggle]]]
          : "select" in value
            ? ["Select", [["onChange", value.select]]]
            : "text" in value
              ? ["TextInput", [["onChange", value.text], ["onSubmit", value.text]]]
              : [undefined, []];
    if (control.name !== sender) {
      this.log("warn", `action ${key} of ${place} sent a value its <${control.name}> does not send`);
      return;
    }
    for (const [name, argument] of calls) {
      const handler = control.props[name];
      if (typeof handler !== "function") {
        continue;
      }
      // A button's handler gets the use only; the others get their value first.
      const result: unknown = name === "onPress" ? handler(use) : handler(argument, use);
      if (result instanceof Promise) {
        result.catch((error: unknown) => this.log("error", `${name} of ${key} in ${place}: ${describe(error)}`));
      }
    }
  }

  /** Renders the copies whose state changed after this promise job. */
  private schedule(copy: Copy): void {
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
        // A rejected job is not a trap: say what failed instead of losing it.
        this.log("error", describe(error));
      }
    });
  }

  private flush(): void {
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

  private render(copy: Copy): void {
    const id = copy.widget.definition.id;
    const effects: (() => void)[] = [];
    let index = 0;
    const order = (): Error =>
      new Error(`widget ${id} called its hooks in another order or number than in its last render`);
    const slot = <K extends Slot["kind"]>(kind: K, create: () => Extract<Slot, { kind: K }>): Extract<Slot, { kind: K }> => {
      const existing = copy.slots[index];
      index += 1;
      if (existing === undefined) {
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
      return existing as Extract<Slot, { kind: K }>;
    };
    const hooks: Hooks = {
      useState: <T>(initial: T): [T, SetState<T>] => {
        const state = slot("state", () => {
          const created: Extract<Slot, { kind: "state" }> = {
            kind: "state",
            value: initial,
            set: (update) => {
              const next = typeof update === "function" ? (update as (current: unknown) => unknown)(created.value) : update;
              if (!copy.removed && !Object.is(created.value, next)) {
                created.value = next;
                this.schedule(copy);
              }
            },
          };
          return created;
        });
        return [state.value as T, state.set as SetState<T>];
      },
      useEffect: (effect, deps) => {
        const state = slot("effect", () => ({ kind: "effect", deps: undefined, cleanup: undefined }));
        if (!copy.rendered || changed(state.deps, deps)) {
          state.deps = deps;
          effects.push(() => {
            const cleanup = state.cleanup;
            state.cleanup = undefined;
            cleanup?.();
            const next = effect();
            state.cleanup = typeof next === "function" ? next : undefined;
          });
        }
      },
      useData: <T>(source: string) => this.data.get(source) as T | undefined,
      useConfig: <T>() => this.config as T,
      useStorage: <T>(key: string): [T | undefined, (next: T) => void] => {
        const state = slot("storage", () => {
          const created: Extract<Slot, { kind: "storage" }> = {
            kind: "storage",
            key,
            value: undefined,
            set: (next) => {
              if (copy.removed) {
                return;
              }
              created.value = next;
              this.schedule(copy);
              storage.set(created.key, next).catch((error: unknown) => {
                this.log("warn", `useStorage(${JSON.stringify(created.key)}) could not keep its value: ${String(error)}`);
              });
            },
          };
          // Read once, when the hook is first called; undefined until the answer, and
          // after it when nothing is stored (404).
          storage.get(key).then(
            (value) => {
              if (!copy.removed && created.value === undefined && value !== undefined) {
                created.value = value;
                this.schedule(copy);
              }
            },
            (error: unknown) => {
              this.log("warn", `useStorage(${JSON.stringify(key)}) could not read its value: ${String(error)}`);
            },
          );
          return created;
        });
        if (state.key !== key) {
          throw new Error(`useStorage keeps the key it was first called with (${JSON.stringify(state.key)})`);
        }
        return [state.value as T | undefined, state.set as (next: T) => void];
      },
      useInterval: (callback, ms) => {
        if (!Number.isInteger(ms) || ms < MIN_INTERVAL_MS) {
          throw new RangeError(`useInterval takes whole milliseconds, at least ${MIN_INTERVAL_MS}; got ${ms}`);
        }
        const state = slot("interval", () => {
          const created: Extract<Slot, { kind: "interval" }> = {
            kind: "interval",
            timer: `t${this.nextTimer++}`,
            ms,
            callback,
            armed: undefined,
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
          ...(e.checked === undefined ? {} : { checked: e.checked }),
          ...(e.disabled === undefined ? {} : { disabled: e.disabled }),
        }));
        return done(
          this.request({
            req: "menu_open",
            anchor: { widget: copy.widget.definition.id, instance_key: copy.key, key: anchor },
            items,
            gesture: use.gesture,
          }),
        );
      },
    };
    const source = copy.widget.definition.data;
    const context = {
      data: source === undefined ? undefined : this.data.get(source),
      config: this.config,
      size: copy.size,
    };
    const controls = new Map<string, Control>();
    const tree = withHooks(hooks, () =>
      logicTree(copy.widget.definition, () => copy.widget.render(context as never), controls),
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
  private send(copy: Copy, tree: WidgetNode): void {
    const widget = copy.widget.definition.id;
    const target = { widget, instance_key: copy.key };
    let request: PluginRequest;
    if (copy.tree === undefined) {
      request = { req: "widget_render", ...target, tree };
    } else {
      const patch = diff(copy.tree, tree);
      if (patch.length === 0) {
        return;
      }
      request =
        JSON.stringify(patch).length < JSON.stringify(tree).length
          ? { req: "widget_patch", ...target, patch }
          : { req: "widget_render", ...target, tree };
    }
    copy.tree = tree;
    this.request(request).catch((error: unknown) => {
      this.log("error", `${request.req} of widget ${widget} copy ${copy.key}: ${describe(error)}`);
      // The browser kept another tree: the next update must not be a patch.
      copy.tree = undefined;
    });
  }

  /** Sets the browser timers of the copy's intervals while it is shown, clears them otherwise. */
  private arm(copy: Copy): void {
    const wanted = copy.shown && !copy.removed;
    for (const slot of copy.slots) {
      if (slot.kind !== "interval" || slot.armed === (wanted ? slot.ms : undefined)) {
        continue;
      }
      const requests: PluginRequest[] = [];
      if (slot.armed !== undefined) {
        requests.push({ req: "timer_clear", timer: slot.timer });
      }
      if (wanted) {
        requests.push({ req: "timer_set", timer: slot.timer, after_ms: slot.ms, every_ms: slot.ms });
      }
      slot.armed = wanted ? slot.ms : undefined;
      for (const request of requests) {
        this.request(request).catch((error: unknown) => {
          this.log("error", `${request.req} ${slot.timer} of widget ${copy.widget.definition.id}: ${describe(error)}`);
        });
      }
    }
  }
}

let runtime: Runtime | undefined;

/** What runs a command: its context fields (only those its menu entry receives) and
 * the gesture token of the use, which requests that need a gesture take. */
export type CommandHandler = (context: CommandContext, gesture: string) => void;

const commands = new Map<string, CommandHandler>();

/**
 * Runs `handler` when the user uses `command`, one of the commands the manifest
 * declares, from a menu entry, a hotkey or a notice button. A second call for the same
 * command replaces the handler.
 */
export function onCommand(command: string, handler: CommandHandler): void {
  commands.set(command, handler);
}

/** A message from one of the plugin's content scripts (`nl.post` there): the tab and
 * frame it came from and the frame's origin, as the browser knows them. */
export interface PageMessage {
  tab: number;
  frame: string;
  origin: string;
  data: string;
}

let pageHandler: ((message: PageMessage) => void) | undefined;

/** What the user typed in the address bar after the plugin's keyword and a space,
 * numbered: `suggest` names the number of the input it answers. */
export interface OmniboxInput {
  input: number;
  text: string;
}

let omniboxHandler: ((input: OmniboxInput) => void) | undefined;

/**
 * Runs `handler` for each address-bar input in the plugin's keyword mode
 * (`omnibox.keyword`); only the text after the keyword arrives, never input from
 * private tabs. A second call replaces the handler.
 */
export function onOmniboxInput(handler: (input: OmniboxInput) => void): void {
  omniboxHandler = handler;
}

/**
 * Runs `handler` for each message of the plugin's content scripts (`page.scripts`). A
 * second call replaces the handler.
 */
export function onPageMessage(handler: (message: PageMessage) => void): void {
  pageHandler = handler;
}

/**
 * The runtime of a plugin's logic widgets; export its `start` and `handle` from the
 * plugin's module. `host` is the plugin host's global `nl` unless a test passes its own.
 */
export function logic(widgets: readonly Widget[], host?: Host): Plugin {
  const nl = host ?? (globalThis as { nl?: Host }).nl;
  if (nl === undefined) {
    throw new Error("logic() runs in the plugin host, which provides the global nl; pass a host to run it elsewhere");
  }
  const created = new Runtime(widgets, nl);
  runtime = created;
  return {
    start: (json) => created.start(json),
    handle: (json, data) => created.handle(json, data),
  };
}

function active(): Runtime {
  if (runtime === undefined) {
    throw new Error("requests need the logic runtime: call logic() first");
  }
  return runtime;
}

/**
 * Opens modal `key` with the tree `render` returns, framed by the browser with the
 * plugin's name. Needs the use of one of the plugin's controls from the last 2 s
 * (`options.use`), which it uses up; rejects with a `RequestError` otherwise (403).
 */
export function openModal(key: string, render: () => unknown, options: ModalOptions): Promise<void> {
  return active().openModal(key, render, options);
}

/** Replaces the tree of the open modal `key`. */
export function updateModal(key: string, render: () => unknown): Promise<void> {
  return active().updateModal(key, render);
}

/** Closes modal `key`. */
export function closeModal(key: string): Promise<void> {
  return active().closeModal(key);
}

/** Writes a line to the browser's log of the plugin (rate-limited by the host). */
export function log(level: LogLevel, text: string): void {
  active().log(level, text);
}

/**
 * Sends any request of host-api section 3. The promise rejects with a `RequestError`:
 * 403 when the capability it needs is not granted.
 */
export function request(request: PluginRequest, body?: Uint8Array): Promise<Answer> {
  return active().request(request, body);
}

async function done(answer: Promise<Answer>): Promise<void> {
  await answer;
}

export const net = {
  /** An HTTPS request to a host the plugin holds `net:<host>` for. */
  async fetch(
    url: string,
    init: { method?: Method; headers?: [string, string][]; body?: Uint8Array } = {},
  ): Promise<{ status: number; headers: [string, string][]; body: Uint8Array | undefined }> {
    const answer = await request(
      { req: "net_fetch", url, method: init.method ?? "GET", headers: init.headers ?? [], stream: false },
      init.body,
    );
    if (answer.response.res !== "net_response") {
      throw new Error(`net_fetch was answered with ${answer.response.res}`);
    }
    return { status: answer.response.status, headers: answer.response.headers, body: answer.data };
  },
};

/** A notice in the status area (`notify`). */
export function notify(text: string): Promise<void> {
  return done(request({ req: "notify", text }));
}

/**
 * Switches the browser to one of the plugin's own themes, by the id in its
 * `theme.json` (`theme_apply`, capability `theme.apply`). At most 10 per minute.
 */
export function applyTheme(theme: string): Promise<void> {
  return done(request({ req: "theme_apply", theme }));
}

/**
 * Sends `data` (at most 16,384 characters) to the plugin's content scripts in tab
 * `tab`, whose `nl.onMessage` listeners get it: in `frame` (as a `PageMessage` named
 * it), or the top frame (`page_post`, capability `page.scripts`). Rejects with 404 when
 * its scripts do not run there. At most 50 a second.
 */
export function postToPage(tab: number, data: string, frame?: string): Promise<void> {
  return done(request({ req: "page_post", tab, data, ...(frame === undefined ? {} : { frame }) }));
}

/**
 * Answers address-bar input `input` with at most 6 rows, which replace the list while
 * it is the latest input (an answer to older input is dropped). Each row has a `key`,
 * one of the commands the manifest declares, which runs with an empty context when
 * chosen, or an `https` `url`, which then opens in the active tab; never both. At most
 * 20 a second.
 */
export function suggest(input: number, rows: SuggestionRow[]): Promise<void> {
  return done(request({ req: "omnibox_suggestions", input, rows }));
}

/** Rejects an answer of another kind than the request's. */
function expect<K extends Response["res"]>(answer: Answer, kind: K): Extract<Response, { res: K }> {
  if (answer.response.res !== kind) {
    throw new Error(`expected a ${kind} answer, got ${answer.response.res}`);
  }
  return answer.response as Extract<Response, { res: K }>;
}

/**
 * The plugin's own storage (host-api, section 3.1). `get` resolves with `undefined`
 * when nothing is stored under the key; while the store is locked, requests reject
 * with 423.
 */
export const storage = {
  async get<T = unknown>(key: string): Promise<T | undefined> {
    try {
      return expect(await request({ req: "storage_get", key }), "value").value as T;
    } catch (error) {
      if (error instanceof RequestError && error.code === 404) {
        return undefined;
      }
      throw error;
    }
  },
  set: (key: string, value: unknown): Promise<void> => done(request({ req: "storage_set", key, value })),
  delete: (key: string): Promise<void> => done(request({ req: "storage_delete", key })),
  /** Keys in order, at most `limit` (1 to 1,000) after `after`; `more` when others follow. */
  async list(options: { prefix?: string; after?: string; limit?: number } = {}): Promise<{ keys: string[]; more: boolean }> {
    const answer = expect(
      await request({
        req: "storage_list",
        limit: options.limit ?? 100,
        ...(options.prefix === undefined ? {} : { prefix: options.prefix }),
        ...(options.after === undefined ? {} : { after: options.after }),
      }),
      "keys",
    );
    return { keys: answer.keys, more: answer.more };
  },
  async usage(): Promise<{ bytes: number; keys: number; quotaBytes: number; maxKeys: number }> {
    const answer = expect(await request({ req: "storage_usage" }), "usage");
    return { bytes: answer.bytes, keys: answer.keys, quotaBytes: answer.quota_bytes, maxKeys: answer.max_keys };
  },
};

/** The plugin's configuration values as the user set them (`config_get`). */
export async function getConfig<T = unknown>(): Promise<T> {
  return expect(await request({ req: "config_get" }), "config").config as T;
}

export const tabs = {
  /** Opens an `http` or `https` page in a new tab (`tabs.write`). */
  open: (url: string, options: { background?: boolean; workspace?: number } = {}): Promise<void> =>
    done(
      request({
        req: "tab_open",
        url,
        background: options.background ?? false,
        ...(options.workspace === undefined ? {} : { workspace: options.workspace }),
      }),
    ),
};
