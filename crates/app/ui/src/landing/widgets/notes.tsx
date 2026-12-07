// Notes and to-do lists. What the user writes is saved by the browser in the profile
// (`landing-notes.json`, not encrypted, never synced): a note shortly after typing
// stops and when it loses the focus, a list at each change.

import { For, Show, createSignal, onCleanup } from "solid-js";
import { CheckIcon, CloseIcon, PlusIcon } from "../../components/icons";
import type { LandingTodo } from "../../bindings/LandingTodo";
import { saveNotes } from "../api";
import { editing, page, say } from "../store";

/** How long after the last key a note is saved, in ms. */
const SAVE_AFTER_MS = 600;

export function Notes(props: { id: number }) {
  let area!: HTMLTextAreaElement;
  const [saved, setSaved] = createSignal(true);
  let timer = 0;
  // The text the user is typing is the page's until it is saved: the browser's
  // answers to other changes must not replace it.
  const initial = page.state!.notes[props.id] ?? "";
  const save = () => {
    clearTimeout(timer);
    if (saved()) return;
    const text = area.value;
    saveNotes({ kind: "note", id: props.id, text })
      .then(() => setSaved(area.value === text))
      .catch((e: Error) => say(e.message, true));
  };
  onCleanup(save);
  return (
    <div class="notes">
      <textarea
        ref={area}
        aria-label="Notes"
        placeholder="Write something down"
        maxlength={20000}
        spellcheck={true}
        disabled={editing()}
        value={initial}
        onInput={() => {
          setSaved(false);
          clearTimeout(timer);
          timer = window.setTimeout(save, SAVE_AFTER_MS);
        }}
        onBlur={save}
      />
      <span class="notes-state" aria-live="polite">
        {saved() ? "Kept on this device, not encrypted" : "Saving…"}
      </span>
    </div>
  );
}

export function Todo(props: { id: number }) {
  let field!: HTMLInputElement;
  const items = () => page.state!.todos[props.id] ?? [];
  const [local, setLocal] = createSignal<LandingTodo[] | null>(null);
  const shown = () => local() ?? items();
  const store = (next: LandingTodo[]) => {
    setLocal(next);
    saveNotes({ kind: "todos", id: props.id, items: next })
      .then(() => setLocal(null))
      .catch((e: Error) => {
        setLocal(null);
        say(e.message, true);
      });
  };
  const left = () => shown().filter((t) => !t.done).length;
  return (
    <div class="todo">
      <form
        class="todo-add"
        onSubmit={(e) => {
          e.preventDefault();
          const text = field.value.trim();
          if (!text) return;
          field.value = "";
          store([...shown(), { text, done: false }]);
        }}
      >
        <input ref={field} aria-label="New to-do" placeholder="Add a to-do" maxlength={300} disabled={editing()} />
        <button type="submit" aria-label="Add" disabled={editing()}>
          <PlusIcon />
        </button>
      </form>
      <ul class="todo-items">
        <For each={shown()}>
          {(item, i) => (
            <li classList={{ done: item.done }}>
              <button
                class="todo-check"
                role="checkbox"
                aria-checked={item.done}
                aria-label={item.text}
                disabled={editing()}
                onClick={() => store(shown().map((t, k) => (k === i() ? { ...t, done: !t.done } : t)))}
              >
                <Show when={item.done}>
                  <CheckIcon />
                </Show>
              </button>
              <span class="todo-text">{item.text}</span>
              <button
                class="todo-remove"
                aria-label={`Remove ${item.text}`}
                disabled={editing()}
                onClick={() => store(shown().filter((_, k) => k !== i()))}
              >
                <CloseIcon size={12} />
              </button>
            </li>
          )}
        </For>
      </ul>
      <Show when={shown().length > 0}>
        <p class="todo-left">{left() === 0 ? "All done" : `${left()} to do`}</p>
      </Show>
    </div>
  );
}
