// The JSX runtime (`jsxImportSource`): JSX evaluates to element descriptions, which the
// build compiles into a widget layout. Nothing is rendered here.

import { createElement, Fragment, type Element } from "./core.ts";

export { Fragment };

export function jsx(type: unknown, props: Record<string, unknown> | null, key?: unknown): Element {
  return createElement(type, props, key, undefined);
}

export const jsxs = jsx;

export declare namespace JSX {
  type Element = import("./core.ts").Element;
  // No HTML or SVG elements: a widget is made only of the SDK's components.
  interface IntrinsicElements {}
  interface IntrinsicAttributes {
    key?: string;
  }
  interface ElementChildrenAttribute {
    children: {};
  }
}
