// The settings, laid out like the browser itself: categories in the sidebar column,
// their settings in a card where the page is (the browser hides the pages while the
// settings are open, see `show_settings` in shell/preferences.rs). Every change applies
// at once.

import { createEffect, createMemo, createRoot, createSignal, For, onMount, Show } from "solid-js";
import { send } from "../app/bridge";
import { moveHighlight } from "../app/highlight";
import { BackIcon, SearchIcon, UserIcon } from "../components/icons";
import { PluginSheets } from "../plugins/card";
import { Item, noteOf } from "./items";
import { registry, type SettingsCategory, type SettingsSection } from "./registry";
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

/** Categories with something to show, filtered by the search field. */
const visible = createRoot(() =>
  createMemo(() => {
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

/** Sets `--i` on an element, which styles/settings.css uses to stagger entrance animations. */
const stagger = (el: HTMLElement, i: number) => el.style.setProperty("--i", String(i));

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
      {/* Outside the pages: a page is drawn again when its sections change, which
          would end a hold in progress. */}
      <PluginSheets />
    </div>
  );
}
