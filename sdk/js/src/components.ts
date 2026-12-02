// The components, one per node of the browser's widget vocabulary
// (docs/plugins/components.md, section 1), with the props of each. Props carry the
// vocabulary's own field names; text fields are taken from children where the node has
// one main text (Text, Badge, Button, Link). There is no `style`, `className`, colour
// or font prop: tones and sizes come from fixed scales.
//
// Components are markers: the build reads their props, it never calls them.

import { COMPONENT, type Bound, type BoundTo, type Condition, type Element, type Formatted, type Use } from "./core.ts";
import type { ChartKind, Direction, Format, Gap, IconName, ImageFit, TextSize, Tone } from "./wire.ts";

type Nothing = null | undefined | boolean;

/** What text may hold: literals, bindings and formatted bindings. */
export type TextChild = string | number | Nothing | Bound<unknown> | Formatted | readonly TextChild[];
/** A text prop: a literal, a binding, or several joined. */
export type TextProp = string | number | Bound<unknown> | Formatted | readonly (string | number | Bound<unknown> | Formatted)[];
/** What a container may hold. */
export type Child = Element | Nothing | readonly Child[];

type NumberProp = number | BoundTo<number>;

export function component<P>(name: string): (props: P) => Element {
  const marker = (): never => {
    throw new Error(`<${name}> is a component: write it in JSX`);
  };
  Object.defineProperty(marker, COMPONENT, { value: name });
  return marker as unknown as (props: P) => Element;
}

/** The JSX name of a component, or `undefined` for anything else. */
export function componentName(type: unknown): string | undefined {
  return typeof type === "function" && COMPONENT in type
    ? ((type as unknown as Record<typeof COMPONENT, string>)[COMPONENT])
    : undefined;
}

export const Stack = component<{ direction?: Direction; gap?: Gap; children?: Child }>("Stack");
export const Grid = component<{ columns: number; children?: Child }>("Grid");
export const Divider = component<{}>("Divider");
export const Spacer = component<{ size?: Gap }>("Spacer");
export const Text = component<{ tone?: Tone; size?: TextSize; children?: TextChild }>("Text");
export const Icon = component<{ name?: IconName; asset?: string; tone?: Tone }>("Icon");
export const Image = component<{
  asset?: string;
  data?: Bound<unknown>;
  fit?: ImageFit;
  max_px: number;
}>("Image");
export const Badge = component<{ tone?: Tone; children?: TextChild }>("Badge");
export const Progress = component<{
  value: NumberProp;
  max: NumberProp;
  label?: TextProp;
  tone?: Tone;
}>("Progress");
export const Meter = component<{
  label: TextProp;
  value: NumberProp;
  max: NumberProp;
  tone?: Tone;
  tags?: readonly string[];
}>("Meter");
export const Sparkline = component<{
  values: readonly number[] | BoundTo<readonly number[]>;
  tone?: Tone;
}>("Sparkline");
export const Chart = component<{
  chart: ChartKind;
  series: readonly {
    label: TextProp;
    tone: Tone;
    values: readonly number[] | BoundTo<readonly number[]>;
  }[];
  labels?: readonly string[] | BoundTo<readonly string[]>;
}>("Chart");
/** A number, written in the interface's locale. Named `Num` so it does not hide `Number`. */
export const Num = component<{
  value: NumberProp;
  format: Extract<Format, "integer" | "percent" | "bytes" | `decimal:${number}`>;
}>("Num");
/** A time in milliseconds since the Unix epoch, written in the interface's locale. */
export const Time = component<{
  value: NumberProp;
  format: Extract<Format, "relative" | "clock" | "date">;
}>("Time");
/** An `https` link that opens in a new tab; the children are its label. */
export const Link = component<{ url: string; children?: TextChild }>("Link");
/** A list of <ListItem> rows (or a <For> of them). */
export const List = component<{ children?: Child }>("List");
/** A row of a <List>; needs a `key`. */
export const ListItem = component<{ children?: Child }>("ListItem");
/** A switch; needs a `key`. `onChange` makes the widget a logic widget. */
export const Toggle = component<{
  label: TextProp;
  note?: TextProp;
  on: boolean | BoundTo<boolean>;
  enabled?: boolean | BoundTo<boolean>;
  onChange?: (on: boolean, use: Use) => void | Promise<void>;
}>("Toggle");
/**
 * A button. In a static widget it runs the plugin command named by `action` (its key
 * is the action unless a `key` is given); `onPress` makes the widget a logic widget.
 */
export const Button = component<{
  tone?: Tone;
  action?: string;
  onPress?: (use: Use) => void | Promise<void>;
  children?: TextChild;
}>("Button");
/** A choice among options; needs a `key`. `onChange` makes the widget a logic widget. */
export const Select = component<{
  options: readonly { key: string; label: string }[];
  value: string | BoundTo<string>;
  onChange?: (key: string, use: Use) => void | Promise<void>;
}>("Select");
/**
 * A single-line text field, never a password field; needs a `key`. `onChange` and
 * `onSubmit` make the widget a logic widget.
 */
export const TextInput = component<{
  placeholder?: string;
  max: number;
  onChange?: (text: string, use: Use) => void | Promise<void>;
  onSubmit?: (text: string, use: Use) => void | Promise<void>;
}>("TextInput");

/**
 * Its children when `when` holds, otherwise `fallback`. A binding tests that the value
 * exists; `eq`, `ne`, `lt` and `gt` compare it. A plain boolean (for example a test of
 * `size`) is decided at build time.
 */
export const Show = component<{
  when: Bound<unknown> | Condition | boolean;
  fallback?: Child;
  children?: Child;
}>("Show");
/** The first <Match> whose `when` holds, otherwise `fallback`. */
export const Switch = component<{ fallback?: Child; children?: Child }>("Switch");
export const Match = component<{ when: Bound<unknown> | Condition | boolean; children?: Child }>(
  "Match",
);

/** Repeats its child for each element of a bound list, at most `max` (1 to 100) times. */
export function For<T>(props: {
  each: Bound<readonly T[]> | BoundTo<readonly T[]>;
  max?: number;
  children: (item: Bound<T>) => Child;
}): Element;
export function For(): never {
  throw new Error("<For> is a component: write it in JSX");
}
Object.defineProperty(For, COMPONENT, { value: "For" });
