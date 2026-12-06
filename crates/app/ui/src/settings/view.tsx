// The settings, laid out like the browser itself: categories in the sidebar column,
// their settings in a card where the page is (the browser hides the pages while the
// settings are open, see `show_settings` in shell/preferences.rs). Every change applies
// at once.

import { createEffect, createMemo, createRoot, createSignal, For, onMount, Show } from "solid-js";
import { send } from "../app/bridge";
import { moveHighlight } from "../app/highlight";
import { BackIcon, SearchIcon } from "../components/icons";
import { PluginSheets } from "../plugins/card";
import { PasswordSheetSlot } from "../sheets/passwords";
import { Item, noteOf } from "./items";
import { atDefault, registry, type SettingItem, type SettingsCategory, type SettingsSection } from "./registry";
import { ui } from "../app/store";
import { onPerform } from "../overlays/menu/actions";

const [query, setQuery] = createSignal("");
const [selected, setSelected] = createSignal<string | null>(null);

// "Manage containers…" in the container picker: the browser opens the settings, this
// shows their containers.
onPerform("containers.manage", () => {
  setQuery("");
  setSelected("containers");
});

/**
 * The words the search finds `item` by: its label, note and keywords, a choice's options
 * and their notes, and its section's title and small print.
 */
function searchText(category: SettingsCategory, section: SettingsSection, item: SettingItem): string {
  const options = item.kind === "choice" ? item.options.map((o) => `${o.label} ${o.note ?? ""}`).join(" ") : "";
  return [category.title, section.title, section.footer, item.label, noteOf(item), item.keywords, options]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();
}

/**
 * Categories with something to show, filtered by the search field: an item is shown
 * when every word typed is found in its words (in any order), and a section's small
 * print when one of its items is.
 */
const visible = createRoot(() =>
  createMemo(() => {
    const words = query().trim().toLowerCase().split(/\s+/).filter(Boolean);
    return registry()
      .map((c) => {
        const sections = c.sections()
          .map((s) => ({
            ...s,
            items: words.length ? s.items.filter((i) => words.every((w) => searchText(c, s, i).includes(w))) : s.items,
          }))
          .filter((s) => s.items.length > 0);
        return { category: c, sections };
      })
      .filter((c) => c.sections.length > 0);
  }),
);

const current = createRoot(() => createMemo(() => visible().find((c) => c.category.id === selected()) ?? visible()[0]));

const closeSettings = () => send({ cmd: "set_settings_open", open: false });

/** Opens the settings at category `id` (from elsewhere in the browser's UI). */
export function showSettingsCategory(id: string) {
  setQuery("");
  setSelected(id);
  send({ cmd: "set_settings_open", open: true });
}

/** The settings of one category. */
function Page(props: { category: SettingsCategory; sections: SettingsSection[] }) {
  return (
    <div class="settings-content">
      <header class="settings-title">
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
          <section class="settings-section">
            <Show when={section.title}>
              <h2>{section.title}</h2>
            </Show>
            <div class="settings-card">
              <For each={section.items}>
                {(item) => (
                  <div
                    class="setting-slot"
                    data-setting={`${props.category.id}/${item.id}`}
                    data-default={atDefault(item) === undefined ? undefined : String(atDefault(item))}
                  >
                    <Item item={item} />
                  </div>
                )}
              </For>
            </div>
            <Show when={section.footer}>
              <p class="settings-footer">{section.footer}</p>
            </Show>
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
  const place = () => moveHighlight(highlight, list.querySelector<HTMLElement>(".settings-category.active"));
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
        <label class="settings-search">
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
          <For each={visible()} fallback={<div class="empty">No setting matches “{query().trim()}”</div>}>
            {(entry) => (
              <button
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
        {/* Password cards the settings ask for rise here, where the sidebar's would. */}
        <PasswordSheetSlot />
      </aside>
      <main class="settings-page" ref={page}>
        <Show when={current()} keyed>
          {(entry) => <Page category={entry.category} sections={entry.sections} />}
        </Show>
      </main>
      {/* Outside the pages: a page is drawn again when its sections change, which
          would end a hold in progress. */}
      <PluginSheets />
    </div>
  );
}
