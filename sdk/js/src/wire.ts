// The browser's widget layout types and the protocol messages of plugin logic,
// generated from the Rust types (`plugins::layout`, `ipc`) by `cargo test`, and the lists of allowed values the build checks at run time. Each
// list is checked against its generated type, so a value added or removed in Rust
// makes this file fail to type-check until the list follows.

import type { WidgetNode } from "../../../crates/ipc/bindings/WidgetNode.ts";
import type { IconName } from "../../../crates/ipc/bindings/IconName.ts";
import type { Format } from "../../../crates/ipc/bindings/Format.ts";
import type { ImageFit } from "../../../crates/ipc/bindings/ImageFit.ts";
import type { ChartKind } from "../../../crates/ipc/bindings/ChartKind.ts";
import type { TestOp } from "../../../crates/ipc/bindings/TestOp.ts";
import type { TestValue } from "../../../crates/ipc/bindings/TestValue.ts";
import type { TextValue } from "../../../crates/ipc/bindings/TextValue.ts";
import type { TextPart } from "../../../crates/ipc/bindings/TextPart.ts";
import type { Binding } from "../../../crates/ipc/bindings/Binding.ts";
import type { Bindable } from "../../../crates/ipc/bindings/Bindable.ts";
import type { SizeClass } from "../../../crates/ipc/bindings/SizeClass.ts";
import type { Condition as Test } from "../../../crates/ipc/bindings/Condition.ts";
import type { LayoutNode } from "../../../crates/ipc/bindings/LayoutNode.ts";
import type { LayoutOp } from "../../../crates/ipc/bindings/LayoutOp.ts";
import type { LayoutTest } from "../../../crates/ipc/bindings/LayoutTest.ts";
// The protocol messages the logic runtime exchanges with the plugin host.
import type { CallResult } from "../../../crates/ipc/bindings/CallResult.ts";
import type { CommandContext } from "../../../crates/ipc/bindings/CommandContext.ts";
import type { Delivery } from "../../../crates/ipc/bindings/Delivery.ts";
import type { LogLevel } from "../../../crates/ipc/bindings/LogLevel.ts";
import type { Method } from "../../../crates/ipc/bindings/Method.ts";
import type { PluginRequest } from "../../../crates/ipc/bindings/PluginRequest.ts";
import type { Response } from "../../../crates/ipc/bindings/Response.ts";
import type { Start } from "../../../crates/ipc/bindings/Start.ts";
import type { SuggestionRow } from "../../../crates/ipc/bindings/SuggestionRow.ts";

export type {
  Bindable,
  Binding,
  CallResult,
  ChartKind,
  CommandContext,
  Delivery,
  Format,
  IconName,
  ImageFit,
  LayoutNode,
  LayoutOp,
  LayoutTest,
  LogLevel,
  Method,
  PluginRequest,
  Response,
  SizeClass,
  Start,
  SuggestionRow,
  Test,
  TestOp,
  TestValue,
  TextPart,
  TextValue,
  WidgetNode,
};

/** The node of `kind`. */
export type NodeOf<K extends WidgetNode["kind"]> = Extract<WidgetNode, { kind: K }>;

export type Tone = NodeOf<"text">["tone"];
export type TextSize = NodeOf<"text">["size"];
export type Direction = NodeOf<"stack">["direction"];
export type Gap = NodeOf<"stack">["gap"];

/** `true` only when `A` and `B` are the same union. */
type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;

export const TONES = ["neutral", "accent", "positive", "warning", "danger"] as const;
export const TEXT_SIZES = ["small", "body"] as const;
export const DIRECTIONS = ["row", "column"] as const;
export const GAPS = ["none", "small", "medium", "large"] as const;
export const IMAGE_FITS = ["contain", "cover"] as const;
export const CHART_KINDS = ["bar", "line"] as const;
export const SIZE_CLASSES = [
  "icon", "chip", "row", "s", "m", "l", "panel", "1x1", "2x1", "2x2", "float-s", "float-m", "page",
] as const;
export const ICON_NAMES = [
  "book", "box", "briefcase", "check", "chevron_down", "chevron_right", "chevron_up",
  "close", "code", "copy", "download", "edit", "eye", "file", "folder", "folder_open",
  "gear", "globe", "heart", "home", "keyboard", "layers", "link", "moon", "more", "muted",
  "pin", "plus", "search", "sparkle", "speaker", "star", "sun", "trash", "user",
] as const;

/** Formats that write numbers; the others write times. */
export const NUMBER_FORMAT = /^(integer|percent|bytes|decimal:[0-6])$/;
export const TIME_FORMAT = /^(relative|clock|date)$/;

const checks: [
  Same<(typeof TONES)[number], Tone>,
  Same<(typeof TEXT_SIZES)[number], TextSize>,
  Same<(typeof DIRECTIONS)[number], Direction>,
  Same<(typeof GAPS)[number], Gap>,
  Same<(typeof IMAGE_FITS)[number], ImageFit>,
  Same<(typeof CHART_KINDS)[number], ChartKind>,
  Same<(typeof SIZE_CLASSES)[number], SizeClass>,
  Same<(typeof ICON_NAMES)[number], IconName>,
] = [true, true, true, true, true, true, true, true];
void checks;
