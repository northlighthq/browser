// The address bar's list: what Enter does with the typed text, then history, open tabs
// and the search engine's suggestions. Drawn below the field in the sidebar, and on the
// surface over the page for the top bar (see dropdown.tsx).

import { For, Match, Show, Switch } from "solid-js";
import { shownAddress } from "../app/address";
import type { UiSuggestion } from "../bindings/UiSuggestion";
import { defaultEngine } from "../settings/engines";
import { GlobeIcon, PuzzleIcon, SearchIcon } from "../components/icons";
import { faviconOf, ui } from "../app/store";

/** A row of the address bar's list: what Enter does with the typed text, or a suggestion. */
export type Row = UiSuggestion | { kind: "typed"; text: string };

/** The heading a row of the address bar's list goes under. */
type Group = "typed" | "tabs" | "history" | "search" | "plugin";
const GROUP_NAMES: Record<Group, string> = { typed: "", tabs: "Open tabs", history: "History", search: "Search suggestions", plugin: "" };
const groupOf = (row: Row): Group =>
  row.kind === "typed" || row.kind === "search" || row.kind === "plugin" ? row.kind : row.tab !== null ? "tabs" : "history";

/** Mirrors the address bar's rule closely enough to label the first row: no spaces and a dot or scheme. */
const looksLikeAddress = (text: string) =>
  !/\s/.test(text) && (/^[a-z][a-z0-9+.-]*:/i.test(text) || /\.[a-z]{2,}(\/|:|$)/i.test(text) || text.startsWith("localhost"));

/**
 * The icon of a row: an open tab's favicon, else the favicon of an open tab on the same
 * host (no favicon is stored for history), else a globe; searches show a magnifier.
 */
function SuggestionIcon(props: { row: Row }) {
  const favicon = () => {
    const row = props.row;
    if (row.kind === "typed" || row.kind === "search" || row.kind === "plugin") return undefined;
    const host = (url: string) => url.replace(/^[a-z]+:\/\/(www\.)?/i, "").split(/[/?#:]/)[0];
    const tab = ui.tabs.find((t) => t.id === row.tab) ?? ui.tabs.find((t) => host(t.url) === host(row.url) && faviconOf(t.id));
    return tab && faviconOf(tab.id);
  };
  const searches = () => props.row.kind === "search" || (props.row.kind === "typed" && !looksLikeAddress(props.row.text));
  return (
    <Switch fallback={<GlobeIcon />}>
      {/* A plugin row's own icon, or its plugin's icon as the mark: a PNG the browser
          process decoded and re-encoded, drawn at the row's icon size. */}
      <Match when={props.row.kind === "plugin" && props.row.icon}>{(src) => <img class="favicon" alt="" src={src()} />}</Match>
      <Match when={props.row.kind === "plugin"}>
        <PuzzleIcon />
      </Match>
      <Match when={searches()}>
        <SearchIcon />
      </Match>
      <Match when={favicon()}>{(src) => <img class="favicon" alt="" src={src()} />}</Match>
    </Switch>
  );
}

/**
 * The list of `rows`, `selected` highlighted. A press chooses a row without taking the
 * focus from the field; the pointer over a row selects it.
 */
export function SuggestionList(props: {
  rows: Row[];
  selected: number;
  onChoose: (row: Row) => void;
  onSelect: (index: number) => void;
  listRef?: ((el: HTMLElement) => void) | undefined;
}) {
  return (
    <div ref={(el) => props.listRef?.(el)} class="suggestions">
      <ul role="listbox" aria-label="Suggestions">
        <For each={props.rows}>
          {(s, i) => (
            <>
            <Show when={i() > 0 && groupOf(s) !== groupOf(props.rows[i() - 1] ?? s)}>
              <li class="suggestion-group" role="presentation">
                {GROUP_NAMES[groupOf(s)]}
              </li>
            </Show>
            <li
              class="suggestion"
              classList={{ selected: i() === props.selected, search: s.kind === "search", typed: s.kind === "typed" }}
              role="option"
              aria-selected={i() === props.selected}
              title={s.kind === "typed" ? undefined : s.url}
              // Keep focus in the address bar until the choice is made.
              onMouseDown={(e) => {
                e.preventDefault();
                props.onChoose(s);
              }}
              onMouseEnter={() => props.onSelect(i())}
            >
              <span class="suggestion-icon">
                <SuggestionIcon row={s} />
              </span>
              <span class="suggestion-text">
                <Switch>
                  <Match when={s.kind === "typed" && s}>
                    {(t) => (
                      <>
                        <span class="suggestion-title">{t().text}</span>
                        <span class="suggestion-url">{looksLikeAddress(t().text) ? "Go to this address" : `Search with ${defaultEngine().name}`}</span>
                      </>
                    )}
                  </Match>
                  {/* One line: the "Search suggestions" heading says what they are. */}
                  <Match when={s.kind === "search" && s}>
                    {(q) => <span class="suggestion-title">{q().title}</span>}
                  </Match>
                  {/* A plugin's row: its title, then its detail or the address it opens. */}
                  <Match when={s.kind === "plugin" && s}>
                    {(p) => (
                      <>
                        <span class="suggestion-title">{p().title}</span>
                        <Show when={p().detail ?? (p().url ? p().url.replace(/^https:\/\//, "") : null)}>
                          {(line) => <span class="suggestion-url">{line()}</span>}
                        </Show>
                      </>
                    )}
                  </Match>
                  <Match when={s.kind !== "typed" && s}>
                    {(p) => (
                      <>
                        <span class="suggestion-title">{p().title || shownAddress(p().url, false)}</span>
                        <span class="suggestion-url">{shownAddress(p().url, true).replace(/^https?:\/\//, "")}</span>
                      </>
                    )}
                  </Match>
                </Switch>
              </span>
              <Show when={s.kind !== "typed" && s.tab !== null}>
                <span class="suggestion-badge">Open tab</span>
              </Show>
              <Show when={s.kind === "plugin" && s.from}>
                {(from) => <span class="suggestion-badge">{from()}</span>}
              </Show>
            </li>
            </>
          )}
        </For>
      </ul>
    </div>
  );
}
