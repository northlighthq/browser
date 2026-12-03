// `widget()`: a widget's description (docs/plugins/widgets.md, section 1.1) and the
// function that renders its layout. The build calls the function once per size the
// widget declares, so a layout can depend on `size` with ordinary JavaScript.

import type { Bound } from "./core.ts";
import type { Child } from "./components.ts";
import type { SizeClass } from "./wire.ts";

const WIDGET: unique symbol = Symbol("widget");

/** The fields of a widget file that the author writes; `layouts` and `logic` are built. */
export interface WidgetDefinition {
  /** `[a-z0-9_-]`, 1 to 32 characters, unique in the plugin. */
  id: string;
  /** Plain text, 1 to 48 characters. */
  title: string;
  /** Placement names with the sizes the widget supports in each. */
  placements: Readonly<Record<string, { sizes: readonly SizeClass[] }>>;
  default_placement?: { placement: string; size: SizeClass };
  /** The id of the plugin's data source that `data` is bound to. */
  data?: string;
  /** The path of the configuration schema that `config` is bound to. */
  config?: string;
  multiple?: boolean;
  pause_when_hidden?: boolean;
}

export interface RenderContext<D, C> {
  /** The last data of the widget's data source. */
  data: Bound<D>;
  /** The configuration of the placed copy. */
  config: Bound<C>;
  /** The size being rendered: a plain string, so layouts may branch on it. */
  size: SizeClass;
}

export interface Widget {
  readonly [WIDGET]: true;
  readonly definition: WidgetDefinition;
  readonly render: (context: RenderContext<any, any>) => Child;
  /** Where `widget()` was called, for messages. */
  readonly stack: string | undefined;
}

export function isWidget(value: unknown): value is Widget {
  return typeof value === "object" && value !== null && WIDGET in value;
}

/**
 * Declares a widget. Export the result from a widget file; the build turns each
 * exported widget into a widget file with one layout per size.
 */
export function widget<D = any, C = any>(
  definition: WidgetDefinition,
  render: (context: RenderContext<D, C>) => Child,
): Widget {
  return {
    [WIDGET]: true,
    definition,
    render: render as Widget["render"],
    stack: new Error().stack,
  };
}
