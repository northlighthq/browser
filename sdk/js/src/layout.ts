// Theme layouts written in JSX (ADR 0031): how a theme arranges the window, as regions
// holding the pieces the browser draws, chosen per layout setting with <Show> and
// <Switch>. `layout()` is run once at build time with the settings and the window as
// bindings, like a static widget, and compiled into the tree `theme.json` carries in
// its `layout` field (`theme::layout::LayoutNode`). The browser checks the tree when
// the theme loads, for every combination of the settings it reads.
//
//   import { layout, Window, TopBar, ... } from "@northlight/widgets/layout";

import { makeBinding, type Bound } from "./core.ts";
import { component, type Child } from "./components.ts";

export { Match, Show, Switch, type Child } from "./components.ts";
export { eq, Fragment, ne } from "./core.ts";
export type { LayoutNode, LayoutOp, LayoutTest } from "./wire.ts";

/** The whole window; the root of every layout. */
export const Window = component<{ children?: Child }>("Window");
/** The bar across the top of the window, which is its title bar; 32 to 64 DIP high. */
export const TopBar = component<{ height: number; children?: Child }>("TopBar");
/** The sidebar beside the pages; 52 to 400 DIP wide. */
export const Sidebar = component<{ width: number; children?: Child }>("Sidebar");
/** Regions side by side. */
export const Row = component<{ children?: Child }>("Row");
/** Regions one above the other. */
export const Column = component<{ children?: Child }>("Column");
/** The page area: the tab's page, or two in split view. */
export const Page = component<{}>("Page");
/** The developer tools' dock, after the page in a <Row> or a <Column>. */
export const Dock = component<{}>("Dock");
/** The tabs as a vertical list, with the pinned tabs above it. */
export const TabList = component<{}>("TabList");
/** The address field with its lock. */
export const Omnibox = component<{}>("Omnibox");
/** Home, back, forward and reload. */
export const NavButtons = component<{}>("NavButtons");
/** The workspace switcher. */
export const Workspaces = component<{}>("Workspaces");
/** The profile button, which starts the footer row. */
export const Footer = component<{}>("Footer");
/** The downloads button. */
export const Downloads = component<{}>("Downloads");
/** Empty space; in the top bar it moves the window. */
export const Spacer = component<{}>("Spacer");
/** Where the widgets of a placement go (`sidebar.top`, `titlebar.trailing`, ...). */
export const Placement = component<{ id: string }>("Placement");

/** The layout settings a layout reads, with the values each can have. */
export interface LayoutSettings {
  address_bar: "sidebar" | "top";
  sidebar_side: "left" | "right";
  compact: boolean;
  dock_side: "right" | "bottom";
}

/** The window a layout arranges. */
export interface LayoutWindow {
  /** Below 960 DIP, 960 to 1599, 1600 and wider. */
  width: "narrow" | "regular" | "wide";
}

export interface LayoutContext {
  settings: Bound<LayoutSettings>;
  window: Bound<LayoutWindow>;
}

const LAYOUT: unique symbol = Symbol("layout");

export interface ThemeLayout {
  readonly [LAYOUT]: true;
  /** `[a-z0-9_-]`, 1 to 32 characters: the name of the file the build writes. */
  readonly id: string;
  readonly render: (context: LayoutContext) => Child;
  /** Where `layout()` was called, for messages. */
  readonly stack: string | undefined;
}

export function isLayout(value: unknown): value is ThemeLayout {
  return typeof value === "object" && value !== null && LAYOUT in value;
}

/**
 * Declares a layout. Export the result; the build writes it to `<id>.layout.json`, the
 * value of a `theme.json`'s `layout`.
 */
export function layout(id: string, render: (context: LayoutContext) => Child): ThemeLayout {
  return { [LAYOUT]: true, id, render, stack: new Error().stack };
}

/** The bindings a layout is rendered with. */
export function layoutContext(): LayoutContext {
  return {
    settings: makeBinding({ root: "settings", path: [], depth: 0 }) as Bound<LayoutSettings>,
    window: makeBinding({ root: "window", path: [], depth: 0 }) as Bound<LayoutWindow>,
  };
}

/** The node kind of each layout component. */
export const LAYOUT_KINDS: ReadonlyMap<unknown, string> = new Map<unknown, string>([
  [Window, "window"],
  [TopBar, "top_bar"],
  [Sidebar, "sidebar"],
  [Row, "row"],
  [Column, "column"],
  [Page, "page"],
  [Dock, "dock"],
  [TabList, "tab_list"],
  [Omnibox, "omnibox"],
  [NavButtons, "nav_buttons"],
  [Workspaces, "workspaces"],
  [Footer, "footer"],
  [Downloads, "downloads"],
  [Spacer, "spacer"],
  [Placement, "placement"],
]);

/** What a layout may read, with the values each can have (`theme::layout::Setting`). */
export const LAYOUT_BINDINGS: Readonly<Record<string, readonly (string | boolean)[]>> = {
  "/settings/address_bar": ["sidebar", "top"],
  "/settings/sidebar_side": ["left", "right"],
  "/settings/compact": [true, false],
  "/settings/dock_side": ["right", "bottom"],
  "/window/width": ["narrow", "regular", "wide"],
};
