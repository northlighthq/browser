// The tab search sheet: every tab of the window, in every workspace, filtered by what is
// typed; choosing one shows it, switching workspace when it is in another. The tabs are
// in the state the browser pushes, so the search asks the browser nothing.

import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import type { UiTab } from "../bindings/UiTab";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { SearchIcon } from "../components/icons";
import { TabIcon } from "../sidebar/tablist/tabicon";
import { Sheet, type SheetState } from "./sheet";

/** The host of an address without `www.`, as the row's second line shows it. */
function hostOf(url: string) {
  try {
    return new URL(url).host.replace(/^www\./, "") || url;
  } catch {
    return url;
  }
}

/**
 * The tabs whose title or address holds every word of `query`, whatever the case: the
 * active workspace's first, then the others', each in the order the sidebar lists them.
 */
export function matchingTabs(tabs: UiTab[], query: string, activeWorkspace: number): UiTab[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = tabs.filter((tab) => {
    const text = `${tab.title} ${tab.url}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
  return [
    ...matches.filter((tab) => tab.workspace === activeWorkspace),
    ...matches.filter((tab) => tab.workspace !== activeWorkspace),
  ];
}

export function TabSearchSheet(props: { sheet: SheetState; ref: (el: HTMLElement) => void }) {
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal(0);
  let field: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;
  // Each opening starts from every tab with the search field focused.
  createEffect(
    on(props.sheet.open, (open) => {
      if (!open) return;
      setQuery("");
      setSelected(0);
      setTimeout(() => field?.focus());
    }),
  );
  const found = createMemo(() => matchingTabs(ui.tabs, query(), ui.activeWorkspace));
  // The selection stays on a row that exists as the list shrinks.
  createEffect(() => {
    if (selected() >= found().length) setSelected(Math.max(0, found().length - 1));
  });
  const workspaceName = (tab: UiTab) =>
    tab.workspace === ui.activeWorkspace ? "" : (ui.workspaces.find((w) => w.id === tab.workspace)?.name ?? "");
  const show = (tab: UiTab) => {
    send({ cmd: "activate", id: tab.id, focus: true });
    props.sheet.hide();
  };
  const move = (by: number) => {
    const count = found().length;
    if (count === 0) return;
    const next = (selected() + by + count) % count;
    setSelected(next);
    list?.querySelectorAll(".visit")[next]?.scrollIntoView({ block: "nearest" });
  };
  return (
    <Sheet sheet={props.sheet} class="tab-search" title="Search tabs" closeLabel="Close tab search" ref={props.ref}>
      <label class="history-search">
        <SearchIcon />
        <input
          ref={field}
          type="search"
          placeholder="Search open tabs"
          aria-label="Search open tabs"
          aria-controls="tab-search-results"
          value={query()}
          onInput={(e) => {
            setQuery(e.currentTarget.value);
            setSelected(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              move(e.key === "ArrowDown" ? 1 : -1);
            } else if (e.key === "Enter") {
              const tab = found()[selected()];
              if (tab) show(tab);
            }
          }}
        />
      </label>
      <div class="sheet-list" id="tab-search-results" role="listbox" aria-label="Open tabs" ref={list}>
        <For
          each={found()}
          fallback={<div class="empty">{query().trim() ? "No tab matches" : "No tabs are open"}</div>}
        >
          {(tab, index) => (
            <div
              class="visit"
              classList={{ selected: index() === selected() }}
              role="option"
              aria-selected={index() === selected()}
              title={tab.url}
              onPointerMove={() => setSelected(index())}
            >
              <button class="visit-open" tabIndex={-1} onClick={() => show(tab)}>
                <span class="visit-icon">
                  <TabIcon tab={tab} />
                </span>
                <span class="visit-text">
                  <span class="visit-title">{tab.title || hostOf(tab.url)}</span>
                  <span class="visit-host">{hostOf(tab.url)}</span>
                </span>
                <Show when={workspaceName(tab)}>{(name) => <span class="visit-time">{name()}</span>}</Show>
              </button>
            </div>
          )}
        </For>
      </div>
    </Sheet>
  );
}
