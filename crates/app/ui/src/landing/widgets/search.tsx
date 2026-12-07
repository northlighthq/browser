// The search box. It does not search by itself: the browser takes the text through
// the address bar's own path (the default engine, keywords, custom engines), so the
// box searches exactly as the address bar does, and follows any change to it.
// Suggestions come from the browser's endpoint, which decides whether anything may be
// sent: while typing, 60 ms after the last key, an older request aborted and an input
// asked about before answered from memory at once.

import { For, Show, createSignal, onCleanup } from "solid-js";
import { SearchIcon } from "../../components/icons";
import { search, suggest } from "../api";
import { editing, say } from "../store";

export function Search(props: { engine: string }) {
  let input!: HTMLInputElement;
  const [list, setList] = createSignal<string[]>([]);
  const [active, setActive] = createSignal(-1);
  const seen = new Map<string, string[]>();
  let typed = "";
  let controller: AbortController | null = null;
  let timer = 0;
  onCleanup(() => {
    clearTimeout(timer);
    controller?.abort();
  });

  const showList = (items: string[]) => {
    setList(items);
    setActive(-1);
  };
  const ask = (query: string) => {
    controller = new AbortController();
    suggest(query, controller.signal)
      .then((items) => {
        if (seen.size > 50) seen.clear();
        seen.set(query, items);
        if (input.value === query) showList(items);
      })
      // An aborted or refused request shows no suggestions; typing goes on.
      .catch(() => {});
  };
  const onInput = () => {
    clearTimeout(timer);
    controller?.abort();
    typed = input.value;
    const query = typed;
    if (!query.trim()) return showList([]);
    const known = seen.get(query);
    if (known) return showList(known);
    timer = window.setTimeout(() => ask(query), 60);
  };
  const mark = (index: number) => {
    setActive(index);
    input.value = index < 0 ? typed : (list()[index] ?? typed);
  };
  const submit = (text: string) => {
    if (!text.trim()) return;
    showList([]);
    search(text).catch((e: Error) => say(e.message, true));
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const n = list().length;
    if (e.key === "Escape" && n) {
      e.preventDefault();
      mark(-1);
      showList([]);
    } else if (e.key === "ArrowDown" && n) {
      e.preventDefault();
      mark(active() + 1 < n ? active() + 1 : -1);
    } else if (e.key === "ArrowUp" && n) {
      e.preventDefault();
      mark(active() < 0 ? n - 1 : active() - 1);
    }
  };

  return (
    <form
      class="search"
      classList={{ open: list().length > 0 }}
      role="search"
      onSubmit={(e) => {
        e.preventDefault();
        submit(input.value);
      }}
    >
      <SearchIcon />
      <input
        ref={input}
        type="search"
        name="q"
        placeholder="Search the web"
        aria-label={`Search with ${props.engine}`}
        autocomplete="off"
        role="combobox"
        aria-autocomplete="list"
        aria-controls="suggest"
        aria-expanded={list().length > 0}
        aria-activedescendant={active() >= 0 ? `suggest-${active()}` : undefined}
        disabled={editing()}
        onInput={onInput}
        onKeyDown={onKeyDown}
        onBlur={() => showList([])}
        onFocus={() => {
          const known = seen.get(input.value);
          if (known) showList(known);
        }}
      />
      <span class="engine">{props.engine}</span>
      <Show when={list().length > 0}>
        <ul id="suggest" class="suggest" role="listbox" aria-label="Suggestions">
          <For each={list()}>
            {(item, i) => (
              <li
                id={`suggest-${i()}`}
                role="option"
                aria-selected={active() === i()}
                classList={{ on: active() === i() }}
                onMouseDown={(e) => {
                  e.preventDefault();
                  input.value = item;
                  submit(item);
                }}
              >
                <SearchIcon />
                <span>{item}</span>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </form>
  );
}

/** Focuses the page's search box, if it shows one. */
export function focusSearch(): boolean {
  const box = document.querySelector<HTMLInputElement>(".search input");
  if (!box || box.disabled) return false;
  box.focus();
  return true;
}
