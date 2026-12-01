// The settings, laid out like the browser itself: categories in the sidebar column,
// their settings in a card where the page is (the browser hides the pages while the
// settings are open, see `show_settings` in shell.rs). Every change applies at once.
//
// Categories are registered, not hard-coded: `registerCategory` adds one with its
// sections and items, described as data (toggles, choices, ranges, folders, or a
// custom element), so widgets and plugins can add their own. Built-in categories
// register themselves at the end of this file.
//
// Only interface and browsing preferences belong here. Security settings (sandbox,
// process flags, the startup guard) are never read from the profile, which other
// programs can write.

import { createEffect, createMemo, createSignal, For, type JSX, Match, onMount, Show, Switch } from "solid-js";
import type { AddressBar } from "../bindings/AddressBar";
import type { Container } from "../bindings/Container";
import type { FilterList } from "../bindings/FilterList";
import type { MenuTarget } from "../bindings/MenuTarget";
import type { SidebarSide } from "../bindings/SidebarSide";
import type { Accent } from "../bindings/Accent";
import type { Corners } from "../bindings/Corners";
import type { Density } from "../bindings/Density";
import { send } from "../app/bridge";
import { EngineList, SuggestionToggle, suggestionNote } from "./engines";
import { BackIcon, BoxIcon, DownloadIcon, LayersIcon, LockIcon, PlusIcon, SearchIcon, SunIcon, UserIcon } from "../components/icons";
import { COLOR_NAMES } from "../sidebar/spaces";
import { ui } from "../app/store";
import { editInline } from "../sidebar/tablist";
import { topBarShown } from "../layout/topbar";

// ------------------------------------------------------------------ registry

interface Base {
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

const [registry, setRegistry] = createSignal<SettingsCategory[]>([]);

/** Adds (or replaces, by id) a settings category. Returns a function that removes it. */
export function registerCategory(category: SettingsCategory): () => void {
  setRegistry((all) => [...all.filter((c) => c.id !== category.id), category].sort((a, b) => a.order - b.order));
  return () => setRegistry((all) => all.filter((c) => c.id !== category.id));
}

/** The item registered under `key` (`category/item`). */
function itemByKey(key: string): SettingItem | undefined {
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

// ------------------------------------------------------------------ view

const noteOf = (item: Base) => (typeof item.note === "function" ? item.note() : item.note);

const [query, setQuery] = createSignal("");
const [selected, setSelected] = createSignal<string | null>(null);

/** Categories with something to show, filtered by the search field. */
const visible = createMemo(() => {
  const q = query().trim().toLowerCase();
  return registry()
    .map((c) => {
      const sections = c.sections()
        .map((s) => ({
          ...s,
          items: q
            ? s.items.filter((i) => `${c.title} ${s.title ?? ""} ${i.label} ${noteOf(i) ?? ""}`.toLowerCase().includes(q))
            : s.items,
        }))
        .filter((s) => s.items.length > 0);
      return { category: c, sections };
    })
    .filter((c) => c.sections.length > 0);
});

const current = createMemo(() => visible().find((c) => c.category.id === selected()) ?? visible()[0]);

export const closeSettings = () => send({ cmd: "set_settings_open", open: false });

/** Sets `--i` on an element, which styles.css uses to stagger entrance animations. */
const stagger = (el: HTMLElement, i: number) => el.style.setProperty("--i", String(i));

function ToggleItem(props: { item: Extract<SettingItem, { kind: "toggle" }> }) {
  return (
    <label class="setting">
      <ItemText item={props.item} />
      <input
        type="checkbox"
        class="switch-input"
        checked={props.item.value()}
        onChange={(e) => props.item.set(e.currentTarget.checked)}
      />
    </label>
  );
}

function ItemText(props: { item: Base }) {
  return (
    <span class="setting-text">
      <span class="setting-label">{props.item.label}</span>
      <Show when={noteOf(props.item)}>{(note) => <span class="setting-note">{note()}</span>}</Show>
    </span>
  );
}

function ChoiceItem(props: { item: Extract<SettingItem, { kind: "choice" }> }) {
  return (
    <Show
      when={props.item.layout === "list"}
      fallback={
        <div class="setting">
          <ItemText item={props.item} />
          <div class="segmented" role="radiogroup" aria-label={props.item.label}>
            <For each={props.item.options}>
              {(o) => (
                <button
                  class="segment"
                  classList={{ selected: props.item.value() === o.value }}
                  role="radio"
                  aria-checked={props.item.value() === o.value}
                  onClick={() => props.item.set(o.value)}
                >
                  {o.label}
                </button>
              )}
            </For>
          </div>
        </div>
      }
    >
      <div class="choices" role="radiogroup" aria-label={props.item.label}>
        <For each={props.item.options}>
          {(o) => (
            <button
              class="choice"
              classList={{ selected: props.item.value() === o.value }}
              role="radio"
              aria-checked={props.item.value() === o.value}
              onClick={() => props.item.set(o.value)}
            >
              <span class="choice-dot" />
              <span class="setting-text">
                <span class="setting-label">{o.label}</span>
                <Show when={o.note}>
                  <span class="setting-note">{o.note}</span>
                </Show>
              </span>
            </button>
          )}
        </For>
      </div>
    </Show>
  );
}

function RangeItem(props: { item: Extract<SettingItem, { kind: "range" }> }) {
  const [draft, setDraft] = createSignal(props.item.value());
  return (
    <div class="setting column">
      <ItemText item={props.item} />
      <div class="setting-row">
        <input
          type="range"
          class="range"
          min={props.item.min}
          max={props.item.max}
          step={props.item.step}
          value={draft()}
          aria-label={props.item.label}
          onInput={(e) => setDraft(Number(e.currentTarget.value))}
          onChange={() => props.item.set(draft())}
        />
        <span class="range-value">{props.item.format(draft())}</span>
        <Show when={props.item.reset}>
          {(reset) => (
            <button
              class="button"
              onClick={() => {
                reset()();
                queueMicrotask(() => setDraft(props.item.value()));
              }}
            >
              Default
            </button>
          )}
        </Show>
      </div>
    </div>
  );
}

function FolderItem(props: { item: Extract<SettingItem, { kind: "folder" }> }) {
  const [editing, setEditing] = createSignal(false);
  const [error, setError] = createSignal("");
  let input!: HTMLInputElement;
  const save = () => {
    const path = input.value.trim();
    if (!path) return setEditing(false);
    // Absolute paths only: `/...` on Linux, `C:\...` or `\\server\...` on Windows. The
    // browser checks again.
    if (!/^(\/|[A-Za-z]:[\\/]|\\\\)/.test(path)) return setError("Use an absolute path");
    setError("");
    setEditing(false);
    props.item.set(path);
  };
  return (
    <div class="setting column">
      <ItemText item={props.item} />
      <Show
        when={editing()}
        fallback={
          <div class="setting-row">
            <code class="path" title={props.item.value()}>
              {props.item.value() || "None"}
            </code>
            <button class="button" onClick={() => setEditing(true)}>
              Change
            </button>
            <Show when={props.item.chosen()}>
              <button class="button" onClick={() => props.item.set(null)}>
                Reset
              </button>
            </Show>
          </div>
        }
      >
        <div class="setting-row">
          <input
            ref={(el) => {
              input = el;
              queueMicrotask(() => el.focus());
            }}
            class="text-input"
            value={props.item.value()}
            aria-label={props.item.label}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") save();
              else if (e.key === "Escape") setEditing(false);
            }}
          />
          <button class="button primary" onClick={save}>
            Save
          </button>
        </div>
        <Show when={error()}>
          <span class="setting-error">{error()}</span>
        </Show>
      </Show>
    </div>
  );
}

function Item(props: { item: SettingItem }) {
  return (
    <Switch>
      <Match when={props.item.kind === "toggle" && props.item}>{(i) => <ToggleItem item={i() as Extract<SettingItem, { kind: "toggle" }>} />}</Match>
      <Match when={props.item.kind === "choice" && props.item}>{(i) => <ChoiceItem item={i() as Extract<SettingItem, { kind: "choice" }>} />}</Match>
      <Match when={props.item.kind === "range" && props.item}>{(i) => <RangeItem item={i() as Extract<SettingItem, { kind: "range" }>} />}</Match>
      <Match when={props.item.kind === "folder" && props.item}>{(i) => <FolderItem item={i() as Extract<SettingItem, { kind: "folder" }>} />}</Match>
      <Match when={props.item.kind === "custom" && props.item}>{(i) => (i() as Extract<SettingItem, { kind: "custom" }>).render()}</Match>
    </Switch>
  );
}

/** The settings of one category, entering with a staggered animation. */
function Page(props: { category: SettingsCategory; sections: SettingsSection[] }) {
  let n = 0;
  return (
    <div class="settings-content">
      <header class="settings-title" ref={(el) => stagger(el, n++)}>
        <span class="settings-title-icon">{props.category.icon()}</span>
        <div>
          <h1>{props.category.title}</h1>
          <Show when={props.category.description}>
            <p>{props.category.description}</p>
          </Show>
        </div>
      </header>
      <For each={props.sections}>
        {(section) => (
          <section class="settings-section" ref={(el) => stagger(el, n++)}>
            <Show when={section.title}>
              <h2>{section.title}</h2>
            </Show>
            <div class="settings-card">
              <For each={section.items}>
                {(item) => (
                  <div class="setting-slot" data-setting={`${props.category.id}/${item.id}`}>
                    <Item item={item} />
                  </div>
                )}
              </For>
            </div>
          </section>
        )}
      </For>
    </div>
  );
}

export function SettingsView() {
  let list!: HTMLDivElement;
  let highlight!: HTMLSpanElement;
  let search!: HTMLInputElement;
  // The selected category's background springs from row to row, like the active tab's.
  const place = () => {
    const row = list.querySelector<HTMLElement>(".settings-category.active");
    highlight.classList.toggle("visible", !!row);
    if (!row) return;
    highlight.style.setProperty("--y", `${row.offsetTop}px`);
    highlight.style.setProperty("--h", `${row.offsetHeight}px`);
  };
  onMount(() => {
    queueMicrotask(place);
    search.focus();
  });
  // The density changes the rows' height: the background follows.
  createEffect(() => {
    void ui.settings.density;
    queueMicrotask(place);
  });
  let page!: HTMLElement;
  const choose = (id: string) => {
    const all = visible();
    const from = all.findIndex((c) => c.category.id === current()?.category.id);
    const to = all.findIndex((c) => c.category.id === id);
    if (from === to) return;
    // The new category enters from the direction it lies in the list.
    page.style.setProperty("--dir", to > from ? "1" : "-1");
    page.scrollTop = 0;
    setSelected(id);
    queueMicrotask(place);
  };
  const step = (delta: number) => {
    const all = visible();
    const index = all.findIndex((c) => c.category.id === current()?.category.id);
    const next = all[(index + delta + all.length) % all.length];
    if (next) choose(next.category.id);
  };
  return (
    <div
      class="settings"
      role="dialog"
      aria-label="Settings"
      onKeyDown={(e) => {
        if (e.key === "Escape") closeSettings();
        else if (e.key === "ArrowDown" && e.altKey) step(1);
        else if (e.key === "ArrowUp" && e.altKey) step(-1);
      }}
    >
      <aside class="settings-nav">
        <nav class="nav">
          <button class="icon" title="Back to the pages (Esc)" aria-label="Close settings" onClick={closeSettings}>
            <BackIcon />
          </button>
          <span class="settings-nav-title">Settings</span>
        </nav>
        <label class="omnibox settings-search">
          <SearchIcon />
          <input
            ref={search}
            placeholder="Search settings"
            aria-label="Search settings"
            value={query()}
            onInput={(e) => {
              setQuery(e.currentTarget.value);
              queueMicrotask(place);
            }}
          />
        </label>
        <div class="list settings-categories" ref={list} role="tablist" aria-label="Setting categories">
          <span ref={highlight} class="highlight" aria-hidden="true" />
          <For each={visible()} fallback={<div class="empty">No setting matches</div>}>
            {(entry, i) => (
              <button
                ref={(el) => stagger(el, i())}
                class="row settings-category"
                classList={{ active: current()?.category.id === entry.category.id }}
                role="tab"
                aria-selected={current()?.category.id === entry.category.id}
                onClick={() => choose(entry.category.id)}
              >
                <span class="settings-category-icon">{entry.category.icon()}</span>
                <span class="title">{entry.category.title}</span>
                <Show when={query().trim()}>
                  <span class="group-count">{entry.sections.reduce((n, s) => n + s.items.length, 0)}</span>
                </Show>
              </button>
            )}
          </For>
        </div>
        <footer class="footer settings-footer">
          <span class="avatar large">
            <UserIcon />
          </span>
          <span class="settings-account">
            <span class="settings-account-name">Local profile</span>
            <span class="setting-note">Nothing is synced</span>
          </span>
        </footer>
      </aside>
      <main class="settings-page" ref={page}>
        <Show when={current()} keyed>
          {(entry) => <Page category={entry.category} sections={entry.sections} />}
        </Show>
      </main>
    </div>
  );
}

// ------------------------------------------------------------------ built-in categories

/**
 * A small drawing of the window in the chosen layout. The window itself is hidden
 * behind the settings, so this is where a layout change is seen as it happens: its
 * parts glide to their new places.
 */
function LayoutPreview() {
  return (
    <div
      class="layout-preview"
      classList={{ right: ui.settings.sidebarSide === "right", top: topBarShown(), compact: ui.compact }}
      aria-hidden="true"
    >
      <div class="preview-sidebar">
        <span class="preview-address" />
        <span class="preview-tab" />
        <span class="preview-tab" />
        <span class="preview-tab" />
      </div>
      <div class="preview-column">
        <span class="preview-address" />
        <div class="preview-page" />
      </div>
    </div>
  );
}

/** Smallest memory budget, in MiB; matches `settings::MIN_MEMORY_BUDGET_MB`. */
const MIN_BUDGET_MB = 128;

/** Sends the look with `change` applied over the current choices. */
function setLook(change: Partial<{ accent: Accent; density: Density; corners: Corners; glass: boolean }>) {
  const { accent, density, corners, glass } = ui.settings;
  send({ cmd: "set_appearance", accent, density, corners, glass, ...change });
}

const ACCENTS: { value: Accent; label: string }[] = [
  { value: "blue", label: "Blue" },
  { value: "green", label: "Green" },
  { value: "purple", label: "Purple" },
  { value: "orange", label: "Orange" },
  { value: "pink", label: "Pink" },
  { value: "graphite", label: "Graphite" },
];

/** The accent colours as swatches. */
function AccentSwatches() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Accent colour</span>
        <span class="setting-note">Selections, switches and highlights</span>
      </span>
      <div class="accent-swatches" role="radiogroup" aria-label="Accent colour">
      <For each={ACCENTS}>
        {(a) => (
          <button
            class="accent-swatch"
            classList={{ selected: ui.settings.accent === a.value }}
            data-accent={a.value}
            role="radio"
            aria-checked={ui.settings.accent === a.value}
            aria-label={a.label}
            title={a.label}
            onClick={() => setLook({ accent: a.value })}
          />
        )}
      </For>
      </div>
    </div>
  );
}

registerCategory({
  id: "appearance",
  title: "Appearance",
  description: "How the browser looks.",
  icon: SunIcon,
  order: 10,
  sections: () => [
    {
      items: [
        {
          kind: "choice",
          id: "theme",
          label: "Theme",
          layout: "segmented",
          options: [
            { value: "dark", label: "Dark" },
            { value: "light", label: "Light" },
            { value: "system", label: "System" },
          ],
          value: () => (ui.settings.followSystem ? "system" : ui.light ? "light" : "dark"),
          set: (theme) => {
            const system = theme === "system";
            send({ cmd: "set_follow_system_theme", follow: system });
            const light = system ? !matchMedia("(prefers-color-scheme: dark)").matches : theme === "light";
            send({ cmd: "set_theme", light });
          },
        },
      ],
    },
    {
      title: "Look",
      items: [
        { kind: "custom", id: "accent", label: "Accent colour", render: () => <AccentSwatches /> },
        {
          kind: "choice",
          id: "density",
          label: "Density",
          note: "Text size and the height of rows",
          layout: "segmented",
          options: [
            { value: "compact", label: "Compact" },
            { value: "normal", label: "Normal" },
            { value: "spacious", label: "Spacious" },
          ],
          value: () => ui.settings.density,
          set: (density) => setLook({ density: density as Density }),
        },
        {
          kind: "choice",
          id: "corners",
          label: "Corners",
          layout: "segmented",
          options: [
            { value: "square", label: "Square" },
            { value: "normal", label: "Normal" },
            { value: "round", label: "Round" },
          ],
          value: () => ui.settings.corners,
          set: (corners) => setLook({ corners: corners as Corners }),
        },
        {
          kind: "toggle",
          id: "glass",
          label: "Glass",
          note: "Frosted glass behind the address bar's suggestions and the site cards",
          value: () => ui.settings.glass,
          set: (glass) => setLook({ glass }),
        },
      ],
    },
    {
      title: "Layout",
      items: [
        { kind: "custom", id: "layout-preview", label: "Layout preview", render: () => <LayoutPreview /> },
        {
          kind: "choice",
          id: "address-bar",
          label: "Address bar",
          note: "With the navigation buttons, above the tabs or above the page",
          layout: "segmented",
          options: [
            { value: "sidebar", label: "Sidebar" },
            { value: "top", label: "Top" },
          ],
          value: () => ui.settings.addressBar,
          set: (position) => send({ cmd: "set_address_bar", position: position as AddressBar }),
        },
        {
          kind: "choice",
          id: "sidebar-side",
          label: "Sidebar position",
          layout: "segmented",
          options: [
            { value: "left", label: "Left" },
            { value: "right", label: "Right" },
          ],
          value: () => ui.settings.sidebarSide,
          set: (side) => send({ cmd: "set_sidebar_side", side: side as SidebarSide }),
        },
        {
          kind: "toggle",
          id: "compact",
          label: "Compact sidebar",
          note: () =>
            topBarShown()
              ? "Icons only; it widens when a sheet needs room"
              : "Icons only; it widens when the address bar or a sheet needs room",
          value: () => ui.compact,
          set: (compact) => send({ cmd: "set_compact", compact }),
        },
      ],
    },
  ],
});

registerCategory({
  id: "search",
  title: "Search",
  description: "Where the address bar sends what is not an address.",
  icon: SearchIcon,
  order: 20,
  sections: () => [
    {
      items: [
        {
          kind: "custom",
          id: "engine",
          label: "Search engine",
          note: "Add, edit or remove engines and their keywords",
          render: () => <EngineList />,
        },
      ],
    },
    {
      title: "Suggestions",
      items: [
        {
          kind: "custom",
          id: "remote-suggestions",
          label: "Suggestions from the search engine",
          note: suggestionNote,
          render: () => <SuggestionToggle />,
        },
      ],
    },
  ],
});

registerCategory({
  id: "downloads",
  title: "Downloads",
  description: "Where downloaded files are saved.",
  icon: DownloadIcon,
  order: 30,
  sections: () => [
    {
      items: [
        {
          kind: "folder",
          id: "download-dir",
          label: "Download folder",
          note: () => (ui.settings.customDownloadDir ? "Chosen here" : "The system's download folder"),
          value: () => ui.settings.downloadDir,
          chosen: () => ui.settings.customDownloadDir,
          set: (path) => send({ cmd: "set_download_dir", path }),
        },
      ],
    },
  ],
});

registerCategory({
  id: "privacy",
  title: "Privacy",
  description: "What pages and trackers can do.",
  icon: LockIcon,
  order: 40,
  sections: () => [
    {
      title: "Blocking",
      items: [
        {
          kind: "toggle",
          id: "ad-blocking",
          label: "Block ads and trackers",
          note: "Requests and page elements that the filter lists below match. The shield in the address bar allows ads on a site until the browser closes",
          value: () => ui.settings.adBlocking,
          set: (enabled) => send({ cmd: "set_ad_blocking", enabled }),
        },
      ],
    },
    {
      title: "Filter lists",
      items: [
        ...ui.settings.filters.lists.map(
          (entry): SettingItem => ({
            kind: "toggle",
            id: `list-${entry.list}`,
            label: entry.name,
            note: () => listNote(entry.list),
            value: () => listState(entry.list)?.enabled ?? false,
            set: (enabled) => send({ cmd: "set_filter_list", list: entry.list, enabled }),
          }),
        ),
        { kind: "custom", id: "lists-update", label: "Update filter lists now", render: () => <ListsUpdate /> },
      ],
    },
  ],
});

/** The container whose delete waits for a second click. */
const [deleting, setDeleting] = createSignal<number | null>(null);

/** One container: name (double-click to rename), colour, and delete. */
function ContainerSetting(props: { container: Container }) {
  const c = () => props.container;
  const locked = () => !!c().keyring;
  const tabs = () => ui.tabs.filter((t) => t.session.kind === "container" && t.session.id === c().id).length;
  let name!: HTMLSpanElement;
  return (
    <div class="setting column container-setting" data-color={c().color}>
      <div class="setting-row">
        <span class="container-dot" />
        <span class="setting-text">
          <span
            ref={name}
            class="setting-label"
            title="Double-click to rename"
            onDblClick={() => editInline(name, c().name, "Container name", (value) => send({ cmd: "rename_container", id: c().id, name: value }))}
          >
            {c().name}
          </span>
          <span class="setting-note">
            {locked()
              ? "Protected: its tabs open once its keyring is unlocked (Passwords & keys). Its cookies and site data are not encrypted on disk"
              : `Own cookies and site data${tabs() ? `, ${tabs()} open tab${tabs() === 1 ? "" : "s"}` : ""}`}
          </span>
        </span>
        <Show when={locked()}>
          <span class="container-lock" title="Locked">
            <LockIcon />
          </span>
        </Show>
        <button
          class="button"
          classList={{ danger: deleting() === c().id }}
          title={deleting() === c().id ? "Closes its tabs; its data is removed when the browser next starts" : "Delete container"}
          onClick={() => {
            if (deleting() !== c().id) return setDeleting(c().id);
            setDeleting(null);
            send({ cmd: "delete_container", id: c().id });
          }}
          onBlur={() => deleting() === c().id && setDeleting(null)}
        >
          {deleting() === c().id ? "Delete?" : "Delete"}
        </button>
      </div>
      <div class="swatches" role="radiogroup" aria-label="Colour">
        <For each={COLOR_NAMES}>
          {(color) => (
            <button
              class="swatch color-swatch"
              classList={{ selected: c().color === color }}
              data-color={color}
              role="radio"
              aria-checked={c().color === color}
              aria-label={color}
              onClick={() => send({ cmd: "set_container_color", id: c().id, color })}
            />
          )}
        </For>
      </div>
    </div>
  );
}

const listState = (list: FilterList) => ui.settings.filters.lists.find((l) => l.list === list);

/** "3 hours ago" for a time in seconds since 1970. */
function ago(seconds: number): string {
  const minutes = Math.max(0, Math.round((Date.now() / 1000 - seconds) / 60));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

function listNote(list: FilterList): string {
  const state = listState(list);
  if (!state) return "";
  const updated = state.updated === null ? null : `updated ${ago(state.updated)}`;
  if (state.error) return updated ? `Update failed, using the copy ${updated}: ${state.error}` : `Not available: ${state.error}`;
  if (updated) return `U${updated.slice(1)}`;
  if (!state.enabled) return "Off";
  return ui.settings.filters.updating ? "Downloading" : "Not downloaded yet";
}

function ListsUpdate() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Lists are checked for updates daily</span>
        <Show
          when={ui.settings.filters.error}
          fallback={<span class="setting-note">{ui.settings.filters.updating ? "Updating" : "Downloaded over HTTPS and checked before use"}</span>}
        >
          {(error) => <span class="setting-error">{error()}</span>}
        </Show>
      </span>
      <button class="button" disabled={ui.settings.filters.updating} onClick={() => send({ cmd: "update_filter_lists" })}>
        Update now
      </button>
    </div>
  );
}

registerCategory({
  id: "containers",
  title: "Containers",
  description:
    "Each container keeps its own cookies and site data in the profile, so sites see separate identities. Open one from the new tab row's right-click menu, or make it a workspace's default.",
  icon: BoxIcon,
  order: 45,
  sections: () => [
    {
      items: [
        ...ui.containers.map(
          (c): SettingItem => ({ kind: "custom", id: `container-${c.id}`, label: c.name, render: () => <ContainerSetting container={c} /> }),
        ),
        {
          kind: "custom",
          id: "new-container",
          label: "New container",
          render: () => (
            <button class="setting container-add" onClick={() => send({ cmd: "new_container" })}>
              <PlusIcon />
              <span class="setting-label">New container</span>
            </button>
          ),
        },
      ],
    },
  ],
});

registerCategory({
  id: "memory",
  title: "Memory",
  description: "How background tabs are kept within a budget.",
  icon: LayersIcon,
  order: 50,
  // The memory budget exists only where the browser can measure and compress memory.
  sections: () =>
    ui.settings.memoryBudgetMb === null
      ? []
      : [
          {
            items: [
              {
                kind: "range",
                id: "memory-budget",
                label: "Memory budget",
                note: "Above it, background tabs are compressed in memory and then unloaded, least recently used first",
                min: MIN_BUDGET_MB,
                max: 8192,
                step: 128,
                format: (mib) => (mib >= 1024 ? `${(mib / 1024).toFixed(1)} GiB` : `${mib} MiB`),
                value: () => ui.settings.memoryBudgetMb ?? 1024,
                set: (mib) => send({ cmd: "set_memory_budget", mib: Math.max(MIN_BUDGET_MB, Math.round(mib)) }),
                reset: () => send({ cmd: "set_memory_budget", mib: null }),
              },
            ],
          },
        ],
});
