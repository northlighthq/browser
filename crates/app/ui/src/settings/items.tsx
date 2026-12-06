// How each kind of settings item is drawn: toggles, choices, ranges, folders, text,
// lists of text, and custom elements.

import { createEffect, createSignal, For, Match, on, Show, Switch } from "solid-js";
import { atDefault, resetItem, type Base, type SettingItem } from "./registry";

/** An item's note, read now. */
export const noteOf = (item: Base) => (typeof item.note === "function" ? item.note() : item.note);

function ToggleItem(props: { item: Extract<SettingItem, { kind: "toggle" }> }) {
  return (
    <label class="setting">
      <ItemText item={props.item} hint={props.item.default() ? "On" : "Off"} />
      <input
        type="checkbox"
        class="switch-input"
        checked={props.item.value()}
        onChange={(e) => props.item.set(e.currentTarget.checked)}
      />
    </label>
  );
}

/**
 * An item's label and note; `hint` names the default, said only while the item holds
 * another value.
 */
function ItemText(props: { item: Base; hint?: string | undefined }) {
  const differs = () => atDefault(props.item as SettingItem) === false;
  return (
    <span class="setting-text">
      <span class="setting-label">{props.item.label}</span>
      <Show when={noteOf(props.item)}>{(note) => <span class="setting-note">{note()}</span>}</Show>
      <Show when={differs() && props.hint}>
        {(hint) => <span class="setting-note setting-default-hint">Default: {hint()}</span>}
      </Show>
    </span>
  );
}

/**
 * Options as a list, one row each with its note. An option with `confirm` is chosen
 * only after the user confirms, in a row that opens under it and says what choosing it
 * removes; Escape or Cancel keeps the current choice.
 */
export function ChoiceList(props: {
  label: string;
  options: { value: string; label: string; note?: string | undefined; confirm?: string | undefined }[];
  value: string;
  /** The option marked as the default, if any. */
  default?: string | undefined;
  set: (value: string) => void;
}) {
  const [asking, setAsking] = createSignal<string | null>(null);
  const choose = (o: { value: string; confirm?: string | undefined }) => {
    if (o.value === props.value) return setAsking(null);
    if (o.confirm) return setAsking(o.value);
    setAsking(null);
    props.set(o.value);
  };
  return (
    <div class="choices" role="radiogroup" aria-label={props.label}>
      <For each={props.options}>
        {(o) => (
          <>
            <button
              type="button"
              class="choice"
              classList={{ selected: props.value === o.value, asking: asking() === o.value }}
              role="radio"
              aria-checked={props.value === o.value}
              onClick={() => choose(o)}
            >
              <span class="choice-dot" />
              <span class="setting-text">
                <span class="setting-label">
                  {o.label}
                  <Show when={props.default === o.value}>
                    <span class="setting-default">Default</span>
                  </Show>
                </span>
                <Show when={o.note}>
                  <span class="setting-note">{o.note}</span>
                </Show>
              </span>
            </button>
            <Show when={asking() === o.value && o.confirm}>
              {(question) => (
                <ConfirmRow
                  text={question()}
                  action={o.label}
                  onConfirm={() => {
                    setAsking(null);
                    props.set(o.value);
                  }}
                  onCancel={() => setAsking(null)}
                />
              )}
            </Show>
          </>
        )}
      </For>
    </div>
  );
}

/**
 * The question before an action that removes something: what goes, then Cancel and the
 * action. It takes the keyboard on Cancel, so that Enter right after the click that
 * opened it does not confirm; Escape cancels.
 */
export function ConfirmRow(props: { text: string; action: string; onConfirm: () => void; onCancel: () => void }) {
  return (
    <div
      class="confirm-row"
      role="alertdialog"
      aria-label={props.text}
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        e.preventDefault();
        e.stopPropagation();
        props.onCancel();
      }}
    >
      <span class="confirm-text">{props.text}</span>
      <span class="confirm-actions">
        <button type="button" class="button" ref={(el) => queueMicrotask(() => el.focus({ preventScroll: true }))} onClick={() => props.onCancel()}>
          Cancel
        </button>
        <button type="button" class="button danger" onClick={() => props.onConfirm()}>
          {props.action}
        </button>
      </span>
    </div>
  );
}

/**
 * A button for an action that removes or resets something: the first click asks in a
 * row under it (`ConfirmRow`), the action runs only once confirmed.
 */
export function ConfirmButton(props: { label: string; question: string; disabled?: boolean; onConfirm: () => void }) {
  const [asking, setAsking] = createSignal(false);
  return (
    <>
      <button type="button" class="button" disabled={props.disabled} aria-expanded={asking()} onClick={() => setAsking(!asking())}>
        {props.label}
      </button>
      <Show when={asking()}>
        <ConfirmRow
          text={props.question}
          action={props.label}
          onConfirm={() => {
            setAsking(false);
            props.onConfirm();
          }}
          onCancel={() => setAsking(false)}
        />
      </Show>
    </>
  );
}

function ChoiceItem(props: { item: Extract<SettingItem, { kind: "choice" }> }) {
  return (
    <Show
      when={props.item.layout === "list"}
      fallback={
        <div class="setting">
          <ItemText item={props.item} hint={props.item.options.find((o) => o.value === props.item.default())?.label} />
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
      {/* The question the options answer, then the options: a list without its label
          read as several settings. */}
      <div class="setting column choice-setting">
        <ItemText item={props.item} />
        <ChoiceList
          label={props.item.label}
          options={props.item.options}
          value={props.item.value()}
          default={props.item.default()}
          set={(v) => props.item.set(v)}
        />
      </div>
    </Show>
  );
}

function RangeItem(props: { item: Extract<SettingItem, { kind: "range" }> }) {
  const [draft, setDraft] = createSignal(props.item.value());
  // The browser's value replaces the draft when it changes (a reset from the menu).
  createEffect(on(() => props.item.value(), (value) => setDraft(value), { defer: true }));
  const fallback = () => props.item.default();
  return (
    <div class="setting column">
      <ItemText item={props.item} hint={fallback() === undefined ? undefined : props.item.format(fallback()!)} />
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
        <Show when={fallback() !== undefined && draft() !== fallback()}>
          <button class="button" onClick={() => resetItem(props.item)}>
            Default
          </button>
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
  const fallback = () => props.item.default();
  return (
    <div class="setting column">
      <ItemText item={props.item} hint={fallback() === "" ? "empty" : fallback()} />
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
        <Show when={atDefault(props.item) === false}>
          <button class="button" onClick={() => resetItem(props.item)}>
            Default
          </button>
        </Show>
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
  const fallback = () => props.item.default();
  return (
    <div class="setting column">
      <ItemText item={props.item} hint={fallback()?.length === 0 ? "empty" : fallback()?.join(", ")} />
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
        <Show when={atDefault(props.item) === false}>
          <button class="button" onClick={() => resetItem(props.item)}>
            Default
          </button>
        </Show>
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
