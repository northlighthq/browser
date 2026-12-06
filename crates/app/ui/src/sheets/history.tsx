// The history sheet: the pages visited in this session, newest first, grouped by day,
// with a search. The browser keeps history in memory only, so the list ends where the
// session began; it answers each question with a `history` message. Above it, while
// sync carries open tabs, the tabs of the user's other devices (remotetabs.tsx).

import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import type { UiHistory } from "../bindings/UiHistory";
import type { UiVisit } from "../bindings/UiVisit";
import { send } from "../app/bridge";
import { CloseIcon, GlobeIcon, SearchIcon, TrashIcon } from "../components/icons";
import { askRemoteTabs, RemoteTabs } from "./remotetabs";
import { Sheet, type SheetState } from "./sheet";

const [answer, setAnswer] = createSignal<UiHistory | null>(null);

/** Takes the browser's answer to the last question; older answers are dropped. */
export const onHistory = (message: UiHistory) => setAnswer(message);

const [query, setQuery] = createSignal("");
const ask = () => send({ cmd: "list_history", query: query() });

/** The host of an address without `www.`, as the row's second line shows it. */
function hostOf(url: string) {
  try {
    return new URL(url).host.replace(/^www\./, "");
  } catch {
    return url;
  }
}

const time = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit" });
const date = new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" });

/** The heading of a visit's day: Today, Yesterday or the date. */
function dayOf(at: number, now = new Date()) {
  const day = new Date(at * 1000);
  const start = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((start(now) - start(day)) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  return date.format(day);
}

function Visit(props: { visit: UiVisit; open: (url: string) => void }) {
  return (
    <div class="visit" title={props.visit.url}>
      <button class="visit-open" onClick={() => props.open(props.visit.url)}>
        <span class="visit-icon">
          <GlobeIcon />
        </span>
        <span class="visit-text">
          <span class="visit-title">{props.visit.title || hostOf(props.visit.url)}</span>
          <span class="visit-host">{hostOf(props.visit.url)}</span>
        </span>
        <span class="visit-time">{time.format(new Date(props.visit.at * 1000))}</span>
      </button>
      <button
        class="icon small visit-forget"
        title="Remove from history"
        aria-label={`Remove ${props.visit.title || hostOf(props.visit.url)} from history`}
        onClick={() => {
          send({ cmd: "forget_visit", url: props.visit.url });
          ask();
        }}
      >
        <CloseIcon size={12} />
      </button>
    </div>
  );
}

export function HistorySheet(props: { sheet: SheetState; ref: (el: HTMLElement) => void }) {
  const [confirming, setConfirming] = createSignal(false);
  let field: HTMLInputElement | undefined;
  // Each opening starts from the whole list with the search field focused.
  createEffect(
    on(props.sheet.open, (open) => {
      if (!open) return;
      setQuery("");
      setConfirming(false);
      ask();
      askRemoteTabs();
      setTimeout(() => field?.focus());
    }),
  );
  const current = () => {
    const a = answer();
    return a && a.query === query() ? a : null;
  };
  const days = createMemo(() => {
    const groups: { day: string; visits: UiVisit[] }[] = [];
    for (const visit of current()?.visits ?? []) {
      const day = dayOf(visit.at);
      if (groups.at(-1)?.day !== day) groups.push({ day, visits: [] });
      groups.at(-1)?.visits.push(visit);
    }
    return groups;
  });
  const open = (url: string) => {
    send({ cmd: "open_tab", url });
    props.sheet.hide();
  };
  return (
    <Sheet
      sheet={props.sheet}
      class="history"
      title="History"
      closeLabel="Close history"
      ref={props.ref}
      actions={
        <button
          class="icon small history-clear"
          classList={{ confirm: confirming() }}
          title={confirming() ? "Click again to clear this session's history" : "Clear history"}
          aria-label="Clear history"
          disabled={(current()?.visits.length ?? 0) === 0 && query() === ""}
          onClick={() => {
            if (!confirming()) return setConfirming(true);
            setConfirming(false);
            send({ cmd: "clear_history" });
            ask();
          }}
          onBlur={() => setConfirming(false)}
        >
          <Show when={confirming()} fallback={<TrashIcon />}>
            Clear?
          </Show>
        </button>
      }
    >
      <label class="history-search">
        <SearchIcon />
        <input
          ref={field}
          type="search"
          placeholder="Search history"
          aria-label="Search history"
          value={query()}
          onInput={(e) => {
            setQuery(e.currentTarget.value);
            ask();
          }}
          onKeyDown={(e) => {
            const first = current()?.visits[0];
            if (e.key === "Enter" && first) open(first.url);
          }}
        />
      </label>
      <div class="sheet-list">
        <RemoteTabs query={query()} open={open} />
        <For
          each={days()}
          fallback={
            <div class="empty">
              {query().trim() ? "No page matches" : "Pages you visit show here until the browser closes"}
            </div>
          }
        >
          {(group) => (
            <>
              <div class="history-day">{group.day}</div>
              <For each={group.visits}>{(visit) => <Visit visit={visit} open={open} />}</For>
            </>
          )}
        </For>
        <Show when={current()?.more}>
          <div class="history-more">Only the latest pages are listed; search to find older ones</div>
        </Show>
      </div>
    </Sheet>
  );
}
