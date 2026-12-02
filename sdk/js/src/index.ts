// Widgets for the browser, written in JSX (ADR 0030). A static widget uses only
// literals, bindings to `data` and `config`, <For>, <Show>, <Switch> and actions named
// by string; the build compiles it into the widget file the browser reads. Hooks and
// event handlers make a logic widget, which runs in the plugin host.

export {
  Badge,
  Button,
  Chart,
  Divider,
  For,
  Grid,
  Icon,
  Image,
  Link,
  List,
  ListItem,
  Match,
  Meter,
  Num,
  Progress,
  Select,
  Show,
  Spacer,
  Sparkline,
  Stack,
  Switch,
  Text,
  TextInput,
  Time,
  Toggle,
  type Child,
  type TextChild,
  type TextProp,
} from "./components.ts";
export {
  eq,
  exists,
  format,
  Fragment,
  gt,
  lt,
  ne,
  useConfig,
  useData,
  useEffect,
  useInterval,
  useState,
  useStorage,
  type Bound,
  type BoundTo,
  type Condition,
  type Element,
  type Formatted,
} from "./core.ts";
export { widget, type RenderContext, type Widget, type WidgetDefinition } from "./widget.ts";
export type { Direction, Format, Gap, IconName, ImageFit, SizeClass, TextSize, Tone, WidgetNode } from "./wire.ts";
