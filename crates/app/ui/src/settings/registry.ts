// The settings' registry. Categories are registered, not hard-coded: `registerCategory`
// adds one with its sections and items, described as data (toggles, choices, ranges,
// folders, text, lists of text, or a custom element), so widgets and plugins can add
// their own. The built-in
// categories register themselves (builtin.ts).
//
// Only interface and browsing preferences belong here. Security settings (sandbox,
// process flags, the startup guard) are never read from the profile, which other
// programs can write.

import { createSignal, type JSX } from "solid-js";
import type { MenuTarget } from "../bindings/MenuTarget";

export interface Base {
  id: string;
  label: string;
  note?: string | (() => string);
}

export type SettingItem =
  | (Base & { kind: "toggle"; value: () => boolean; set: (on: boolean) => void })
  | (Base & {
      kind: "choice";
      /** `list` shows one row per option with its note; `segmented` a compact control. */
      layout: "list" | "segmented";
      options: { value: string; label: string; note?: string }[];
      value: () => string;
      set: (value: string) => void;
    })
  | (Base & {
      kind: "range";
      min: number;
      max: number;
      step: number;
      format: (value: number) => string;
      value: () => number;
      set: (value: number) => void;
      reset?: () => void;
    })
  | (Base & {
      kind: "folder";
      value: () => string;
      /** Whether the folder was chosen here (else it is the system's). */
      chosen: () => boolean;
      set: (path: string | null) => void;
    })
  | (Base & {
      kind: "string";
      value: () => string;
      set: (value: string) => void;
      maxLength: number;
      /** `url` asks for an https address and checks it before saving. */
      input: "text" | "url";
    })
  | (Base & {
      kind: "list";
      value: () => string[];
      set: (value: string[]) => void;
      maxItems: number;
      input: "text" | "url";
    })
  | (Base & { kind: "custom"; render: () => JSX.Element });

export interface SettingsSection {
  title?: string;
  items: SettingItem[];
}

export interface SettingsCategory {
  id: string;
  title: string;
  description?: string;
  icon: () => JSX.Element;
  /** Position in the list; built-in categories use multiples of 10. */
  order: number;
  /** Read on every render, so items can depend on state; a category without any is hidden. */
  sections: () => SettingsSection[];
}

/** The registered categories, ordered by `order`. */
export const [registry, setRegistry] = createSignal<SettingsCategory[]>([]);

/** Adds (or replaces, by id) a settings category. Returns a function that removes it. */
export function registerCategory(category: SettingsCategory): () => void {
  setRegistry((all) => [...all.filter((c) => c.id !== category.id), category].sort((a, b) => a.order - b.order));
  return () => setRegistry((all) => all.filter((c) => c.id !== category.id));
}

/** The item registered under `key` (`category/item`). */
export function itemByKey(key: string): SettingItem | undefined {
  const [category, id] = key.split("/");
  const c = registry().find((c) => c.id === category);
  return c?.sections().flatMap((s) => s.items).find((i) => i.id === id);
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
    resettable: (item.kind === "range" && !!item.reset) || (item.kind === "folder" && item.chosen()),
  };
}

/** Carries out a settings item's menu entry (`setting.toggle`, `.choose`, `.reset`). */
export function performSetting(action: string, key: string, value: string | null) {
  const item = itemByKey(key);
  if (!item) return console.error(`no setting ${key}`);
  if (action === "setting.toggle" && item.kind === "toggle") item.set(!item.value());
  else if (action === "setting.choose" && item.kind === "choice" && value !== null) item.set(value);
  else if (action === "setting.reset" && item.kind === "range") item.reset?.();
  else if (action === "setting.reset" && item.kind === "folder") item.set(null);
  else console.error(`setting ${key} has no ${action}`);
}
