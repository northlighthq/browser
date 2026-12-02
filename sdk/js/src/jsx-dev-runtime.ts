// The development form of the JSX runtime, which the build uses: the transform passes
// where each element was written, so errors name the file, line and column.

import { createElement, Fragment, type Element, type Source } from "./core.ts";

export { Fragment };
export type { JSX } from "./jsx-runtime.ts";

export function jsxDEV(
  type: unknown,
  props: Record<string, unknown> | null,
  key: unknown,
  _isStaticChildren: boolean,
  source?: Source,
): Element {
  return createElement(type, props, key, source);
}
