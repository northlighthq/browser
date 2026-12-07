// Search's sources card: a panel beside DuckDuckGo's results page with what other
// sources answered to the same search (shell/search_card.rs). The browser lays the card
// out after the pages and shows it only while the active tab shows Search's results;
// this page draws it into a window it opens with `window.open`, like the dock's parts,
// so it shares this page's renderer and state. Links go through the browser's commands:
// the card's own document never navigates.

import { createEffect, createSignal, Index, Match, Show, Switch, type JSX } from "solid-js";
import { render } from "solid-js/web";
import { send } from "../app/bridge";
import { bodyClass, openChildDocument } from "../app/childdoc";
import { applyLook, ui } from "../app/store";

declare global {
  // Called by the browser process (`search_card::ensure` in shell/search_card.rs) as
  // a user gesture: Chromium lets a page open a window only during one.
  var openSearchCard: () => boolean;
}

/** Window name the browser accepts for the card; `SEARCH_CARD_NAME` in
 * shell/search_card.rs. */
const SEARCH_CARD_NAME = "browser-search-card";

export type CardItem = {
  title: string;
  url: string;
  detail: string;
  facts: string[];
  also: { label: string; url: string } | null;
};

export type CardSource = { id: string; name: string; credit: string } & (
  | { state: "loading" }
  | { state: "done"; items: CardItem[] }
  | { state: "failed"; why: string }
);

/** What the browser sends (`search_card::refresh`): the card of the active tab, or
 * null while none is shown. */
export type SearchCard = { number: number; query: string; sources: CardSource[] };

const [card, setCard] = createSignal<SearchCard | null>(null);

export function setSearchCard(next: SearchCard | null) {
  setCard(next);
}

/** Lets the browser open the card's window, once. */
export function mountSearchCard() {
  let opened = false;
  globalThis.openSearchCard = () => {
    if (opened) return true;
    const doc = openChildDocument(SEARCH_CARD_NAME, "Sources", "search-card-doc");
    if (!doc) return false;
    doc.addEventListener("contextmenu", (e) => e.preventDefault());
    render(() => <SearchCardView doc={doc} />, doc.body);
    opened = true;
    return true;
  };
}

/** Opens `url` as the user asked: in this tab, or in a new one with a modifier or the
 * middle button. */
function follow(e: MouseEvent, url: string) {
  e.preventDefault();
  if (e.button === 1 || e.ctrlKey || e.metaKey || e.shiftKey) send({ cmd: "open_tab", url });
  else if (e.button === 0) send({ cmd: "navigate", input: url });
}

function Link(props: { url: string; class: string; children: JSX.Element }) {
  return (
    <a
      class={props.class}
      href={props.url}
      title={props.url}
      draggable={false}
      onClick={(e) => follow(e, props.url)}
      onAuxClick={(e) => follow(e, props.url)}
    >
      {props.children}
    </a>
  );
}

function SearchCardView(props: { doc: Document }) {
  bodyClass(props.doc, "light", () => ui.light);
  createEffect(() => applyLook(props.doc));
  const number = () => card()?.number;
  // A new search draws a new card, which comes in; answers fill the one shown.
  return (
    <Show when={number()} keyed>
      {(_search) => (
        <aside class="search-card" aria-label="Sources">
          <header class="sc-header">
            <span class="sc-title">Sources</span>
            <span class="sc-query">{card()?.query}</span>
          </header>
          <div class="sc-body">
            <Index each={card()?.sources ?? []}>{(source) => <SourceSection source={source()} />}</Index>
          </div>
        </aside>
      )}
    </Show>
  );
}

function SourceSection(props: { source: CardSource }) {
  const items = () => (props.source.state === "done" ? props.source.items : []);
  const why = () => (props.source.state === "failed" ? props.source.why : "");
  return (
    <section class="sc-source" data-state={props.source.state} aria-busy={props.source.state === "loading"}>
      <h3 class="sc-name">{props.source.name}</h3>
      <Switch>
        <Match when={props.source.state === "loading"}>
          <div class="sc-skeleton" aria-hidden="true">
            <i />
            <i />
            <i />
            <i />
          </div>
        </Match>
        <Match when={props.source.state === "failed"}>
          <p class="sc-note sc-failed">Not available: {why()}</p>
        </Match>
        <Match when={items().length === 0}>
          <p class="sc-note">Nothing found.</p>
        </Match>
        <Match when={items().length > 0}>
          <ul class="sc-items">
            <Index each={items()}>
              {(item) => (
                <li class="sc-item">
                  <Link url={item().url} class="sc-link">
                    <span class="sc-item-title">{item().title}</span>
                    <Show when={item().detail}>
                      <span class="sc-item-detail">{item().detail}</span>
                    </Show>
                  </Link>
                  <span class="sc-facts">
                    {item().facts.join(" · ")}
                    <Show when={item().also}>
                      {(also) => (
                        <>
                          {item().facts.length ? " · " : ""}
                          <Link url={also().url} class="sc-also">
                            {also().label}
                          </Link>
                        </>
                      )}
                    </Show>
                  </span>
                </li>
              )}
            </Index>
          </ul>
          <p class="sc-credit">{props.source.credit}</p>
        </Match>
      </Switch>
    </section>
  );
}
