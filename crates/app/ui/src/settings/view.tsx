// The settings, laid out like the browser itself: a tree of sections and pages in the
// sidebar column, the open page in a card where the page is (the browser hides the
// pages while the settings are open, see `show_settings` in shell/preferences.rs).
// Every change applies at once.
//
// The tree is the browser's own sections, then a divider and one entry per plugin
// (tree.ts). A section opens and closes with its pages folding out from under its row
// (fold.ts). The sliding highlight sits on the section that holds the open page; the
// pages of an open section hang from a guide, which swells beside the open page. With
// the keyboard it works as the tab list does: the open page's row is the tree's one
// stop in the Tab order, Up and Down move between the rows shown, Home
// and End go to either end, Right opens a section or goes to its first page, Left
// closes it or goes back to its row, Enter or Space opens and closes a section; on a
// page Enter opens it and moves the focus into it, Space opens it and keeps the focus
// in the tree. Alt+Up and Alt+Down open the previous or next page from anywhere.

import { createEffect, createMemo, createRoot, createSignal, For, Match, on, onMount, Show, Switch } from "solid-js";
import { send } from "../app/bridge";
import { moveHighlight } from "../app/highlight";
import { BackIcon, ChevronRightIcon, SearchIcon } from "../components/icons";
import { PluginSheets } from "../plugins/card";
import { PasswordSheetSlot } from "../sheets/passwords";
import { Item, noteOf } from "./items";
import { atDefault, pages, sidebarSections, type SettingItem, type SettingsPage, type SettingsSection, type SidebarSection } from "./registry";
import { ui } from "../app/store";
import { onPerform } from "../overlays/menu/actions";
import { captureFold, slideMark } from "./fold";
import { focusable, matchesAll, resolvePage, rowOfPage, searchWords, treeRows, type Row } from "./tree";

const [query, setQuery] = createSignal("");
/** The page asked for; the one shown is the first with results while it has none. */
const [selected, setSelected] = createSignal<string | null>(null);
/** Sections opened in the sidebar. */
const [expanded, setExpanded] = createSignal<ReadonlySet<string>>(new Set());

/**
 * The words the search finds `item` by: its label, note and keywords, a choice's options
 * and their notes, its card's title and small print, and the page and section it is on.
 */
function searchText(section: SidebarSection | undefined, page: SettingsPage, card: SettingsSection, item: SettingItem): string {
  const options = item.kind === "choice" ? item.options.map((o) => `${o.label} ${o.note ?? ""}`).join(" ") : "";
  return [section?.title, page.category, page.title, card.title, card.footer, item.label, noteOf(item), item.keywords, options]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();
}

/** Every registered page with the cards it shows now: all of them, or with a search, the
 * items it finds (a card's small print shows when one of its items is found). */
const shown = createRoot(() =>
  createMemo(() => {
    const words = searchWords(query());
    const sections = new Map(sidebarSections().map((s) => [s.id, s]));
    return pages()
      .filter((p) => sections.has(p.section))
      .map((page) => {
        const cards = page
          .sections()
          .map((card) => ({
            ...card,
            items: words.length ? card.items.filter((i) => matchesAll(words, searchText(sections.get(page.section), page, card, i))) : card.items,
          }))
          .filter((card) => card.items.length > 0);
        return { page, cards, count: cards.reduce((n, c) => n + c.items.length, 0) };
      })
      .filter((entry) => entry.cards.length > 0);
  }),
);

const searching = () => searchWords(query()).length > 0;

/** The sidebar's rows (tree.ts), by key, so that a row keeps its element while it stays. */
const rows = createRoot(() =>
  createMemo(() => {
    const found = searching() ? new Map(shown().map((e) => [e.page.id, e.count])) : null;
    const live = new Set(shown().map((e) => e.page.id));
    return treeRows(
      sidebarSections(),
      pages().filter((p) => live.has(p.id)),
      expanded(),
      found,
    );
  }),
);
const rowByKey = createRoot(() => createMemo(() => new Map(rows().map((r) => [r.key, r]))));

/** The page shown: the one asked for while it shows anything, else the first. */
const current = createRoot(() =>
  createMemo(() => {
    const all = shown();
    const order = rows().flatMap((r) => (r.kind === "page" ? [r.id] : r.kind === "section" && r.page ? [r.page] : []));
    const first = order.map((id) => all.find((e) => e.page.id === id)).find(Boolean) ?? all[0];
    return all.find((e) => e.page.id === selected()) ?? first;
  }),
);

/** The row that stands for the page shown: its own, or its section's while closed. */
const activeKey = createRoot(() =>
  createMemo(() => rowOfPage(current()?.page.id, rows(), pages())?.key),
);

/** The row of the section that holds the page shown, which the highlight sits on. */
const currentKey = createRoot(() =>
  createMemo(() => {
    const section = pages().find((p) => p.id === current()?.page.id)?.section;
    return section === undefined ? undefined : `s:${section}`;
  }),
);

let list: HTMLDivElement | undefined;
let pageBox: HTMLElement | undefined;

/** Places the sliding highlight on the current section's row once the rows are drawn. */
const place = () =>
  queueMicrotask(() => {
    const highlight = list?.querySelector<HTMLElement>(":scope > .highlight");
    if (highlight) moveHighlight(highlight, list?.querySelector<HTMLElement>(".settings-row.current"));
  });

/** Changes the sidebar's rows with `change`, folding them from where they were seen. */
function folding(change: () => void) {
  const finish = list ? captureFold(list) : () => {};
  change();
  queueMicrotask(finish);
  place();
}

/** Opens `section` in the sidebar, or closes it. */
function setOpen(section: string, open: boolean) {
  if (expanded().has(section) === open) return;
  folding(() =>
    setExpanded((all) => {
      const next = new Set(all);
      if (open) next.add(section);
      else next.delete(section);
      return next;
    }),
  );
}

/** Shows page `id` (a page, a section or a page that moved) and opens its section. */
function openPage(id: string): boolean {
  const resolved = resolvePage(id, sidebarSections(), pages());
  if (!resolved) {
    console.error(`no settings page ${id}`);
    return false;
  }
  const section = pages().find((p) => p.id === resolved)?.section;
  if (resolved !== current()?.page.id && pageBox) pageBox.scrollTop = 0;
  setSelected(resolved);
  if (section) setOpen(section, true);
  place();
  // A page opened from elsewhere (a link, Alt+Down) may sit below the sidebar's fold.
  queueMicrotask(() => list?.querySelector(".settings-row.active")?.scrollIntoView({ block: "nearest" }));
  return true;
}

// "Manage containers…" in the container picker: the browser opens the settings, this
// shows their containers.
onPerform("containers.manage", () => {
  setQuery("");
  openPage("containers");
});

const closeSettings = () => send({ cmd: "set_settings_open", open: false });

/** Opens the settings at page `id`: a page, a section, or a page that moved (from
 * elsewhere in the browser's UI, and the browser's `settingsCategory` messages). */
export function showSettingsCategory(id: string) {
  setQuery("");
  openPage(id);
  send({ cmd: "set_settings_open", open: true });
}

declare global {
  // The settings' tree, read by the end-to-end tests through DevTools: every page and
  // its item keys, and the resolution of a key. The UI page is never reachable from web
  // content.
  var settingsTree:
    | {
        pages: () => { id: string; section: string; items: string[] }[];
        open: (id: string) => boolean;
        shown: () => string | undefined;
      }
    | undefined;
}

globalThis.settingsTree = {
  pages: () => pages().map((p) => ({ id: p.id, section: p.section, items: p.sections().flatMap((s) => s.items.map((i) => i.id)) })),
  open: openPage,
  shown: () => current()?.page.id,
};

/** The settings of one page. */
function Page(props: { page: SettingsPage; cards: SettingsSection[] }) {
  const section = () => sidebarSections().find((s) => s.id === props.page.section);
  // The title over the page's own: its section's, and its category's for a plugin.
  const crumb = () => {
    const s = section();
    if (!s || s.id === props.page.id) return null;
    return props.page.category ? `${s.title} › ${props.page.category}` : s.title;
  };
  return (
    <div class="settings-content" data-page={props.page.id}>
      <header class="settings-title">
        <Show when={crumb()}>{(text) => <p class="settings-crumb">{text()}</p>}</Show>
        <h1>{props.page.title}</h1>
        <Show when={props.page.description}>
          <p class="settings-description">{props.page.description}</p>
        </Show>
      </header>
      <For each={props.cards}>
        {(card) => (
          <section class="settings-section">
            {/* A card titled as its page (Startup on the Startup page) needs no title. */}
            <Show when={card.title && card.title !== props.page.title}>
              <h2>{card.title}</h2>
            </Show>
            <div class="settings-card">
              <For each={card.items}>
                {(item) => (
                  <div
                    class="setting-slot"
                    data-setting={`${props.page.id}/${item.id}`}
                    data-default={atDefault(item) === undefined ? undefined : String(atDefault(item))}
                  >
                    <Item item={item} />
                  </div>
                )}
              </For>
            </div>
            <Show when={card.footer}>
              <p class="settings-footer">{card.footer}</p>
            </Show>
          </section>
        )}
      </For>
    </div>
  );
}

/** The rows the keyboard stops at, as drawn. */
const stops = () => [...(list?.querySelectorAll<HTMLElement>(".settings-row:not(.row-ghost)") ?? [])];

function focusRow(el: HTMLElement | undefined) {
  if (!el) return;
  el.focus({ preventScroll: true });
  el.scrollIntoView({ block: "nearest" });
}

/** Moves the focus into the page shown: its first control. */
function focusPage() {
  queueMicrotask(() =>
    pageBox?.querySelector<HTMLElement>("button:not(:disabled), input:not(:disabled), select, textarea, [tabindex='0']")?.focus(),
  );
}

/** What a click, Enter or Space does on a section's row. */
function pressSection(row: Extract<Row, { kind: "section" }>) {
  if (row.leaf && row.page) return openPage(row.page);
  if (searching()) return;
  const open = !row.expanded;
  setOpen(row.id, open);
  // Opening a section shows its first page, unless one of its pages is shown already.
  const shownSection = pages().find((p) => p.id === current()?.page.id)?.section;
  if (open && shownSection !== row.id) {
    const first = rows().find((r) => r.kind === "page" && r.section === row.id);
    if (first?.kind === "page") openPage(first.id);
  }
}

function onTreeKey(e: KeyboardEvent) {
  const el = e.target instanceof HTMLElement ? e.target.closest<HTMLElement>(".settings-row") : null;
  if (!el || e.ctrlKey || e.altKey || e.metaKey) return;
  const row = rowByKey().get(el.dataset.key ?? "");
  if (!row || !focusable(row)) return;
  const all = stops();
  const at = all.indexOf(el);
  const byKey = (key: string | undefined) => all.find((r) => r.dataset.key === key);
  let handled = true;
  if (e.key === "ArrowDown") focusRow(all[Math.min(at + 1, all.length - 1)]);
  else if (e.key === "ArrowUp") focusRow(all[Math.max(at - 1, 0)]);
  else if (e.key === "Home") focusRow(all[0]);
  else if (e.key === "End") focusRow(all.at(-1));
  else if (e.key === "ArrowRight") {
    if (row.kind === "section" && !row.leaf) {
      if (!row.expanded) setOpen(row.id, true);
      else focusRow(all[at + 1]);
    } else handled = false;
  } else if (e.key === "ArrowLeft") {
    if (row.kind === "section" && row.expanded && !searching()) setOpen(row.id, false);
    else if (row.kind === "page") focusRow(byKey(`s:${row.section}`));
    else handled = false;
  } else if (e.key === "Enter" || e.key === " ") {
    if (row.kind === "section" && !row.leaf) pressSection(row);
    else {
      openPage(row.kind === "page" ? row.id : (row.page ?? ""));
      if (e.key === "Enter") focusPage();
    }
  } else handled = false;
  if (handled) e.preventDefault();
}

/** The previous or next page from the one shown, in the order the sidebar lists them,
 * whether their sections are open or not. */
function step(delta: number) {
  const order = shown().map((e) => e.page);
  const sections = sidebarSections();
  const rank = (p: SettingsPage) => {
    const s = sections.find((x) => x.id === p.section);
    return [s?.plugin ? 1 : 0, s?.order ?? 0, p.order] as const;
  };
  order.sort((a, b) => {
    const [x, y] = [rank(a), rank(b)];
    return x[0] - y[0] || x[1] - y[1] || x[2] - y[2];
  });
  const at = order.findIndex((p) => p.id === current()?.page.id);
  const next = order[(at + delta + order.length) % order.length];
  if (next) openPage(next.id);
}

function TreeRow(props: { rowKey: string }) {
  const row = () => rowByKey().get(props.rowKey);
  const active = () => activeKey() === props.rowKey;
  const holdsCurrent = () => currentKey() === props.rowKey;
  return (
    <Show when={row()}>
      {(r) => (
        <Switch>
          <Match when={r().kind === "divider"}>
            <div class="settings-divider" role="separator" data-key={props.rowKey} />
          </Match>
          <Match when={r().kind === "category" && (r() as Extract<Row, { kind: "category" }>)}>
            {(c) => (
              <div class="settings-tree-category" role="presentation" data-key={props.rowKey} data-section={c().section}>
                <span class="title">{c().title}</span>
              </div>
            )}
          </Match>
          <Match when={r().kind === "section" && (r() as Extract<Row, { kind: "section" }>)}>
            {(s) => {
              const info = () => sidebarSections().find((x) => x.id === s().id);
              return (
                <button
                  type="button"
                  class="row settings-row settings-section-row"
                  classList={{ active: active(), current: holdsCurrent(), open: s().expanded, plugin: s().plugin }}
                  data-key={props.rowKey}
                  data-section={s().id}
                  data-page={s().page}
                  role="treeitem"
                  aria-level={1}
                  aria-expanded={s().leaf ? undefined : s().expanded}
                  aria-selected={s().leaf ? active() : undefined}
                  tabIndex={active() ? 0 : -1}
                  onClick={() => pressSection(s())}
                >
                  <span class="settings-row-icon">{info()?.icon()}</span>
                  <span class="title">{s().title}</span>
                  <Show when={s().count !== undefined && !s().expanded}>
                    <span class="group-count">{s().count}</span>
                  </Show>
                  <Show when={!s().leaf}>
                    <span class="settings-chevron" aria-hidden="true">
                      <ChevronRightIcon />
                    </span>
                  </Show>
                </button>
              );
            }}
          </Match>
          <Match when={r().kind === "page" && (r() as Extract<Row, { kind: "page" }>)}>
            {(p) => (
              <button
                type="button"
                class="row settings-row settings-page-row"
                classList={{ active: active(), deep: p().level === 3, last: p().last }}
                data-key={props.rowKey}
                data-page={p().id}
                data-section={p().section}
                role="treeitem"
                aria-level={p().level}
                aria-selected={active()}
                tabIndex={active() ? 0 : -1}
                onClick={() => openPage(p().id)}
              >
                <span class="title">{p().title}</span>
                <Show when={p().count !== undefined}>
                  <span class="group-count">{p().count}</span>
                </Show>
              </button>
            )}
          </Match>
        </Switch>
      )}
    </Show>
  );
}

export function SettingsView() {
  let search!: HTMLInputElement;
  // The section of the page shown starts open.
  const section = pages().find((p) => p.id === current()?.page.id)?.section;
  if (section && !expanded().has(section)) setExpanded(new Set([...expanded(), section]));
  onMount(() => {
    place();
    search.focus();
  });
  // The density changes the rows' height, and rows come and go: the background follows.
  createEffect(() => {
    void ui.settings.density;
    void currentKey();
    void rows();
    place();
  });
  // The mark beside the page shown slides along its section's guide to the next one.
  createEffect(
    on(
      activeKey,
      (now, before) => queueMicrotask(() => list && slideMark(list, before, now)),
      { defer: true },
    ),
  );
  return (
    <div
      class="settings"
      role="dialog"
      aria-label="Settings"
      onKeyDown={(e) => {
        if (e.key === "Escape") closeSettings();
        else if (e.key === "ArrowDown" && e.altKey) step(1);
        else if (e.key === "ArrowUp" && e.altKey) step(-1);
        else return;
        e.preventDefault();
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
              const text = e.currentTarget.value;
              // Cleared, the search leaves the page it showed open.
              if (!searchWords(text).length && current()) {
                const shownPage = current()?.page.id;
                folding(() => {
                  setQuery(text);
                  if (shownPage) openPage(shownPage);
                });
              } else folding(() => setQuery(text));
            }}
            onKeyDown={(e) => {
              // Down goes to the first result in the tree, Enter into the page shown.
              if (e.key === "ArrowDown" && !e.altKey) {
                e.preventDefault();
                focusRow(stops()[0]);
              } else if (e.key === "Enter" && searching()) {
                e.preventDefault();
                focusPage();
              }
            }}
          />
        </label>
        <div class="list settings-tree" ref={list} role="tree" aria-label="Settings pages" onKeyDown={onTreeKey}>
          <span class="highlight" aria-hidden="true" />
          <For each={rows().map((r) => r.key)} fallback={<div class="empty">No setting matches “{query().trim()}”.</div>}>
            {(key) => <TreeRow rowKey={key} />}
          </For>
        </div>
        {/* Password cards the settings ask for rise here, where the sidebar's would. */}
        <PasswordSheetSlot />
      </aside>
      <main class="settings-page" ref={pageBox}>
        <Show when={current()} keyed>
          {(entry) => <Page page={entry.page} cards={entry.cards} />}
        </Show>
      </main>
      {/* Outside the pages: a page is drawn again when its sections change, which
          would end a hold in progress. */}
      <PluginSheets />
    </div>
  );
}
