// How each kind of settings item is drawn: toggles, choices, ranges, folders, text,
// lists of text, and custom elements.

import { createSignal, For, Match, Show, Switch } from "solid-js";
import type { Base, SettingItem } from "./registry";

/** An item's note, read now. */
export const noteOf = (item: Base) => (typeof item.note === "function" ? item.note() : item.note);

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

/** Why `text` is not a valid entry for `input`, or "" when it is. The browser checks
 * again. */
function entryProblem(text: string, input: "text" | "url", maxLength: number): string {
  if ([...text].length > maxLength) return `Use at most ${maxLength} characters`;
  // Control characters are refused by the browser too.
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(text)) return "Use no control characters";
  if (input === "url" && text !== "") {
    try {
      if (new URL(text).protocol !== "https:") return "Use an https address";
    } catch {
      return "Use an https address";
    }
  }
  return "";
}

function StringItem(props: { item: Extract<SettingItem, { kind: "string" }> }) {
  const [error, setError] = createSignal("");
  const save = (input: HTMLInputElement) => {
    const text = input.value.trim();
    if (text === props.item.value()) return setError("");
    const problem = entryProblem(text, props.item.input, props.item.maxLength);
    setError(problem);
    if (!problem) props.item.set(text);
  };
  return (
    <div class="setting column">
      <ItemText item={props.item} />
      <div class="setting-row">
        <input
          class="text-input"
          type={props.item.input === "url" ? "url" : "text"}
          value={props.item.value()}
          maxLength={props.item.maxLength}
          aria-label={props.item.label}
          aria-invalid={error() !== ""}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") save(e.currentTarget);
          }}
          onChange={(e) => save(e.currentTarget)}
        />
      </div>
      <Show when={error()}>
        <span class="setting-error">{error()}</span>
      </Show>
    </div>
  );
}

function ListItem(props: { item: Extract<SettingItem, { kind: "list" }> }) {
  const [error, setError] = createSignal("");
  let input!: HTMLInputElement;
  const add = () => {
    const text = input.value.trim();
    if (!text) return;
    if (props.item.value().length >= props.item.maxItems) return setError(`Add at most ${props.item.maxItems}`);
    const problem = entryProblem(text, props.item.input, 1000);
    setError(problem);
    if (problem) return;
    input.value = "";
    props.item.set([...props.item.value(), text]);
  };
  return (
    <div class="setting column">
      <ItemText item={props.item} />
      <ul class="setting-list" aria-label={props.item.label}>
        <For each={props.item.value()}>
          {(entry, i) => (
            <li class="setting-row">
              <code class="path" title={entry}>
                {entry}
              </code>
              <button
                class="button"
                aria-label={`Remove ${entry}`}
                onClick={() => props.item.set(props.item.value().filter((_, j) => j !== i()))}
              >
                Remove
              </button>
            </li>
          )}
        </For>
      </ul>
      <div class="setting-row">
        <input
          ref={input}
          class="text-input"
          type={props.item.input === "url" ? "url" : "text"}
          aria-label={`Add to ${props.item.label}`}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") add();
          }}
        />
        <button class="button" onClick={add}>
          Add
        </button>
      </div>
      <Show when={error()}>
        <span class="setting-error">{error()}</span>
      </Show>
    </div>
  );
}

/** One item, drawn for its kind. */
export function Item(props: { item: SettingItem }) {
  return (
    <Switch>
      <Match when={props.item.kind === "toggle" && props.item}>{(i) => <ToggleItem item={i() as Extract<SettingItem, { kind: "toggle" }>} />}</Match>
      <Match when={props.item.kind === "choice" && props.item}>{(i) => <ChoiceItem item={i() as Extract<SettingItem, { kind: "choice" }>} />}</Match>
      <Match when={props.item.kind === "range" && props.item}>{(i) => <RangeItem item={i() as Extract<SettingItem, { kind: "range" }>} />}</Match>
      <Match when={props.item.kind === "folder" && props.item}>{(i) => <FolderItem item={i() as Extract<SettingItem, { kind: "folder" }>} />}</Match>
      <Match when={props.item.kind === "string" && props.item}>{(i) => <StringItem item={i() as Extract<SettingItem, { kind: "string" }>} />}</Match>
      <Match when={props.item.kind === "list" && props.item}>{(i) => <ListItem item={i() as Extract<SettingItem, { kind: "list" }>} />}</Match>
      <Match when={props.item.kind === "custom" && props.item}>{(i) => (i() as Extract<SettingItem, { kind: "custom" }>).render()}</Match>
    </Switch>
  );
}
