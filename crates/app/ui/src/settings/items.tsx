// How each kind of settings item is drawn: toggles, choices, ranges, folders, and
// custom elements.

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

/** One item, drawn for its kind. */
export function Item(props: { item: SettingItem }) {
  return (
    <Switch>
      <Match when={props.item.kind === "toggle" && props.item}>{(i) => <ToggleItem item={i() as Extract<SettingItem, { kind: "toggle" }>} />}</Match>
      <Match when={props.item.kind === "choice" && props.item}>{(i) => <ChoiceItem item={i() as Extract<SettingItem, { kind: "choice" }>} />}</Match>
      <Match when={props.item.kind === "range" && props.item}>{(i) => <RangeItem item={i() as Extract<SettingItem, { kind: "range" }>} />}</Match>
      <Match when={props.item.kind === "folder" && props.item}>{(i) => <FolderItem item={i() as Extract<SettingItem, { kind: "folder" }>} />}</Match>
      <Match when={props.item.kind === "custom" && props.item}>{(i) => (i() as Extract<SettingItem, { kind: "custom" }>).render()}</Match>
    </Switch>
  );
}
