// The settings' registry. Pages are registered, not hard-coded: `registerPage` adds one
// with its sections and items, described as data (toggles, choices, ranges, folders,
// text, lists of text, or a custom element), so plugins can add their own. The sidebar
// lists pages under its sections (`registerSidebarSection`): the browser's own sections
// and pages are laid out in tree.ts and register themselves (builtin.ts); a plugin's
// entry and pages come from its schema (plugins.tsx).
//
// Two kinds of "section": a section of the sidebar (General, Appearance…, one per
// plugin) opens into pages, and a page's settings are grouped in sections, cards with a
// title (`SettingsSection`), as a plugin schema's `section` names them.
//
// Only interface and browsing preferences belong here. Security settings (sandbox,
// process flags, the startup guard) are never read from the profile, which other
// programs can write.

import { createSignal, type JSX } from "solid-js";
import type { MenuTarget } from "../bindings/MenuTarget";
import { BROWSER_PAGES, currentKey, splitKey, type BrowserPageId, type PageInfo, type SectionInfo } from "./tree";

export interface Base {
  id: string;
  label: string;
  /** One line under the label: what the item does or what it is now. */
  note?: string | (() => string);
  /** More words the search finds the item by, for what its label and note do not say
   * (the text of a custom item's own controls, other names for the same thing). */
  keywords?: string;
}

/**
 * A settings item. Every kind that holds a value has its `default`, read from what the
 * browser sends (`ui.defaults`, a plugin's schema, Chromium's baseline): the page never
 * writes a default of its own. It is undefined until the browser has sent it. A folder's
 * default is the system's (`chosen` false).
 */
export type SettingItem =
  | (Base & {
      kind: "toggle";
      value: () => boolean;
      default: () => boolean | undefined;
      set: (on: boolean) => void;
      /** The switch cannot be turned now; the note says why. */
      disabled?: () => boolean;
    })
  | (Base & {
      kind: "choice";
      /** `list` shows one row per option with its note; `segmented` a compact control. */
      layout: "list" | "segmented";
      /** `confirm` asks before the option is chosen, saying what choosing it removes. */
      options: { value: string; label: string; note?: string; confirm?: string }[];
      value: () => string;
      default: () => string | undefined;
      set: (value: string) => void;
    })
  | (Base & {
      kind: "range";
      min: number;
      max: number;
      step: number;
      format: (value: number) => string;
      value: () => number;
      default: () => number | undefined;
      set: (value: number) => void;
      /** Goes back to the default in place of `set(default())`. */
      reset?: () => void;
    })
  | (Base & {
      kind: "folder";
      value: () => string;
      /** Whether the folder was chosen here (else it is the system's). */
      chosen: () => boolean;
      /** Asks the browser for the system's folder chooser; the browser checks the
       * folder chosen and sets it, or says why not (`problem`). */
      choose: () => void;
      /** Why the folder last chosen was refused. */
      problem: () => string | undefined;
      /** Goes back to the default folder; folders are only chosen (`choose`). */
      set: (path: null) => void;
    })
  | (Base & {
      kind: "string";
      value: () => string;
      default: () => string | undefined;
      set: (value: string) => void;
      maxLength: number;
      /** `url` asks for an https address and checks it before saving. */
      input: "text" | "url";
    })
  | (Base & {
      kind: "list";
      value: () => string[];
      default: () => string[] | undefined;
      set: (value: string[]) => void;
      maxItems: number;
      input: "text" | "url";
    })
  | (Base & { kind: "custom"; render: () => JSX.Element });

/** A card of settings on a page, with its title. */
export interface SettingsSection {
  title?: string;
  items: SettingItem[];
  /** Small print under the section's card: sources, licences and how things work, which
   * the items' one-line notes leave out. The search finds it. */
  footer?: string;
}

/** A section of the sidebar, with its icon. */
export interface SidebarSection extends SectionInfo {
  icon: () => JSX.Element;
}

/** A page of settings. */
export interface SettingsPage extends PageInfo {
  /** One line under the page's title. */
  description?: string;
  /** Read on every render, so items can depend on state; a page without any is hidden. */
  sections: () => SettingsSection[];
}

/** The registered sections of the sidebar. */
export const [sidebarSections, setSidebarSections] = createSignal<SidebarSection[]>([]);
/** The registered pages. */
export const [pages, setPages] = createSignal<SettingsPage[]>([]);

/** Adds (or replaces, by id) a section of the sidebar. Returns a function that removes it. */
export function registerSidebarSection(section: SidebarSection): () => void {
  setSidebarSections((all) => [...all.filter((s) => s.id !== section.id), section]);
  return () => setSidebarSections((all) => all.filter((s) => s !== section));
}

/** Adds (or replaces, by id) a page. Returns a function that removes it. */
export function registerPage(page: SettingsPage): () => void {
  setPages((all) => [...all.filter((p) => p.id !== page.id), page]);
  return () => setPages((all) => all.filter((p) => p !== page));
}

/** Registers one of the browser's own pages, placed and titled as tree.ts lays it out. */
export function registerBrowserPage(
  id: BrowserPageId,
  page: { description?: string; sections: () => SettingsSection[] },
): () => void {
  const at = BROWSER_PAGES.findIndex((p) => p.id === id);
  const info = BROWSER_PAGES[at];
  // `id` is a BrowserPageId: the type admits only ids tree.ts lays out.
  if (!info) throw new Error(`settings page ${id} is not laid out in tree.ts`);
  return registerPage({ id, section: info.section, title: info.title, order: at, ...page });
}

/** The item registered under `key` (`page/item`, or a key it had before it moved). */
export function itemByKey(key: string): SettingItem | undefined {
  const parts = splitKey(currentKey(key));
  if (!parts) return undefined;
  const page = pages().find((p) => p.id === parts.page);
  return page?.sections().flatMap((s) => s.items).find((i) => i.id === parts.item);
}

/** Whether `item` holds its default; undefined for a custom item, or while the default
 * is not known. */
export function atDefault(item: SettingItem): boolean | undefined {
  switch (item.kind) {
    case "custom":
      return undefined;
    case "folder":
      return !item.chosen();
    case "list": {
      const d = item.default();
      return d === undefined ? undefined : d.length === item.value().length && d.every((x, i) => x === item.value()[i]);
    }
    default: {
      const d = item.default();
      return d === undefined ? undefined : d === item.value();
    }
  }
}

/** Puts `item` back to its default, if it has one and it is known. */
export function resetItem(item: SettingItem) {
  const unknown = () => console.error(`the default of ${item.id} is not known`);
  switch (item.kind) {
    case "custom":
      return;
    case "folder":
      return item.set(null);
    case "range": {
      if (item.reset) return item.reset();
      const d = item.default();
      return d === undefined ? unknown() : item.set(d);
    }
    case "toggle": {
      const d = item.default();
      return d === undefined ? unknown() : item.set(d);
    }
    case "list": {
      const d = item.default();
      return d === undefined ? unknown() : item.set(d);
    }
    default: {
      const d = item.default();
      return d === undefined ? unknown() : item.set(d);
    }
  }
}

/** What the browser needs to build an item's context menu. */
export function settingTarget(key: string): MenuTarget | null {
  const item = itemByKey(key);
  if (!item) return null;
  return {
    kind: "setting",
    key,
    label: item.label,
    setting: item.kind,
    on: item.kind === "toggle" && item.value(),
    choice: item.kind === "choice" ? item.value() : "",
    options: item.kind === "choice" ? item.options.map((o) => ({ value: o.value, label: o.label })) : [],
    resettable: atDefault(item) === false,
  };
}

/** Carries out a settings item's menu entry (`setting.toggle`, `.choose`, `.reset`). */
export function performSetting(action: string, key: string, value: string | null) {
  const item = itemByKey(key);
  if (!item) return console.error(`no setting ${key}`);
  if (action === "setting.toggle" && item.kind === "toggle") item.set(!item.value());
  else if (action === "setting.choose" && item.kind === "choice" && value !== null) item.set(value);
  else if (action === "setting.reset" && atDefault(item) === false) resetItem(item);
  else console.error(`setting ${key} has no ${action}`);
}
