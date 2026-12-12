// The search engine list in the settings: the built-in engines, the ones the user
// added (with their keyword and where they send searches), and the form that adds or
// edits one. The browser validates every engine (`search.rs`); this page only reports
// what it refused.

import { EngineLogo } from "../components/enginelogos";
import { createSignal, For, Show } from "solid-js";
import type { CustomEngine } from "../bindings/CustomEngine";
import type { EngineId } from "../bindings/EngineId";
import type { SearchEngine } from "../bindings/SearchEngine";
import { ask, send } from "../app/bridge";
import { EditIcon, PlusIcon, TrashIcon } from "../components/icons";
import { ui } from "../app/store";
import { MOTION } from "../app/motion";

export const BUILT_IN: { value: SearchEngine; label: string; note: string }[] = [
  { value: "search", label: "Search", note: "DuckDuckGo in the browser's look" },
  { value: "duck_duck_go", label: "DuckDuckGo", note: "No search history kept" },
  { value: "brave", label: "Brave Search", note: "Own independent index" },
  { value: "startpage", label: "Startpage", note: "Google results without tracking" },
  { value: "ecosia", label: "Ecosia", note: "Bing results, funds tree planting" },
  { value: "google", label: "Google", note: "Tracks searches to your account" },
  { value: "bing", label: "Bing", note: "Microsoft" },
];

/** How long a removed engine's row takes to collapse, in ms; matches styles/engines.css. */
const REMOVE_MS = MOTION.exit;

const isSelected = (id: EngineId) => {
  const current = ui.settings.search;
  return typeof id === "string" ? current === id : typeof current !== "string" && current.custom === id.custom;
};

/** The default engine's name and whether it can suggest searches. */
export function defaultEngine(): { name: string; suggests: boolean } {
  const current = ui.settings.search;
  if (typeof current === "string") return { name: BUILT_IN.find((e) => e.value === current)?.label ?? current, suggests: true };
  const custom = ui.settings.customEngines.find((e) => e.id === current.custom);
  return { name: custom?.name ?? "the search engine", suggests: !!custom?.suggest_url };
}

/** The host a template sends searches to, as shown under the engine's name. */
function hostOf(template: string): string {
  try {
    return new URL(template.replace("%s", "x")).host;
  } catch {
    return template;
  }
}

const sentence = (message: string) => message.charAt(0).toUpperCase() + message.slice(1);

function EngineForm(props: { engine?: CustomEngine; onDone: () => void }) {
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let name!: HTMLInputElement;
  let url!: HTMLInputElement;
  let suggest!: HTMLInputElement;
  let keyword!: HTMLInputElement;
  const save = async () => {
    const value = (input: HTMLInputElement) => input.value.trim();
    if (!value(name) || !value(url)) return setError("A name and a search URL are needed");
    setBusy(true);
    try {
      await ask({
        cmd: "save_search_engine",
        id: props.engine?.id ?? null,
        name: value(name),
        search_url: value(url),
        suggest_url: value(suggest) || null,
        keyword: value(keyword) || null,
      });
      props.onDone();
    } catch (e) {
      setError(sentence(e instanceof Error ? e.message : String(e)));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      class="engine-form"
      aria-label={props.engine ? `Edit ${props.engine.name}` : "Add a search engine"}
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
      onKeyDown={(e) => {
        // Escape cancels the form, not the whole settings view.
        e.stopPropagation();
        if (e.key === "Escape") props.onDone();
      }}
    >
      <label class="engine-field">
        <span>Name</span>
        <input
          ref={(el) => {
            name = el;
            queueMicrotask(() => el.focus());
          }}
          name="name"
          value={props.engine?.name ?? ""}
          maxLength={64}
          spellcheck={false}
          autocomplete="off"
        />
      </label>
      <label class="engine-field">
        <span>Keyword</span>
        <input ref={keyword} name="keyword" value={props.engine?.keyword ?? ""} maxLength={32} placeholder="Optional, e.g. w" spellcheck={false} autocomplete="off" />
      </label>
      <label class="engine-field wide">
        <span>Search URL</span>
        <input ref={url} name="search_url" value={props.engine?.search_url ?? ""} placeholder="https://example.org/search?q=%s" spellcheck={false} autocomplete="off" />
      </label>
      <label class="engine-field wide">
        <span>Suggestion URL</span>
        <input
          ref={suggest}
          name="suggest_url"
          value={props.engine?.suggest_url ?? ""}
          placeholder="Optional, OpenSearch format: https://example.org/suggest?q=%s"
          spellcheck={false}
          autocomplete="off"
        />
      </label>
      <p class="setting-note wide">%s marks where the search goes. Only https addresses are accepted.</p>
      <Show when={error()}>
        <span class="setting-error wide" role="alert">
          {error()}
        </span>
      </Show>
      <div class="engine-form-actions wide">
        <button type="button" class="button" onClick={() => props.onDone()}>
          Cancel
        </button>
        <button type="submit" class="button primary" disabled={busy()}>
          {props.engine ? "Save" : "Add"}
        </button>
      </div>
    </form>
  );
}

function CustomRow(props: { engine: CustomEngine; onEdit: () => void }) {
  const [removing, setRemoving] = createSignal(false);
  const select = () => send({ cmd: "set_search_engine", engine: { custom: props.engine.id } });
  const remove = () => {
    setRemoving(true);
    setTimeout(() => send({ cmd: "remove_search_engine", id: props.engine.id }), REMOVE_MS);
  };
  return (
    <div
      class="choice engine"
      classList={{ selected: isSelected({ custom: props.engine.id }), removing: removing() }}
      role="radio"
      tabIndex={0}
      aria-checked={isSelected({ custom: props.engine.id })}
      onClick={select}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
        e.preventDefault();
        select();
      }}
    >
      <span class="choice-dot" />
      <span class="setting-text">
        <span class="setting-label engine-name">
          {props.engine.name}
          <Show when={props.engine.keyword}>{(k) => <kbd class="engine-keyword" title={`Type “${k()} query” in the address bar`}>{k()}</kbd>}</Show>
        </span>
        <span class="setting-note">
          Searches go to {hostOf(props.engine.search_url)}
          <Show when={props.engine.suggest_url}>{(s) => <> · suggestions from {hostOf(s())}</>}</Show>
        </span>
      </span>
      <span class="engine-actions">
        <button
          class="icon small"
          title="Edit"
          aria-label={`Edit ${props.engine.name}`}
          onClick={(e) => {
            e.stopPropagation();
            props.onEdit();
          }}
        >
          <EditIcon />
        </button>
        <button
          class="icon small"
          title="Remove"
          aria-label={`Remove ${props.engine.name}`}
          onClick={(e) => {
            e.stopPropagation();
            remove();
          }}
        >
          <TrashIcon />
        </button>
      </span>
    </div>
  );
}

/** What the suggestions switch does with the current settings. */
export function suggestionNote(): string {
  const engine = defaultEngine();
  if (!ui.settings.remoteSuggestions) return "Off: only open tabs and pages from this session are suggested, and nothing is sent while you type";
  if (!engine.suggests) return `${engine.name} has no suggestion URL, so it suggests nothing`;
  return `What you type goes to ${engine.name}, without cookies. Addresses, long text, passwords, numbers and private tabs never do`;
}

/** The suggestions switch; its note is long, so the text takes the room and the switch stays on the right. */
export function SuggestionToggle() {
  return (
    <label class="setting engine-suggest">
      <span class="setting-text">
        <span class="setting-label">Suggestions from the search engine</span>
        <span class="setting-note">{suggestionNote()}</span>
      </span>
      <input
        type="checkbox"
        class="switch-input"
        checked={ui.settings.remoteSuggestions}
        onChange={(e) => send({ cmd: "set_remote_suggestions", enabled: e.currentTarget.checked })}
      />
    </label>
  );
}

/** Every engine as one radio list, with the custom ones editable in place. */
export function EngineList() {
  // The engine being edited, "new" while adding one, or null.
  const [editing, setEditing] = createSignal<number | "new" | null>(null);
  return (
    <div class="choices engines" role="radiogroup" aria-label="Search engine">
      <For each={BUILT_IN}>
        {(o) => (
          <button
            class="choice"
            classList={{ selected: isSelected(o.value) }}
            role="radio"
            aria-checked={isSelected(o.value)}
            onClick={() => send({ cmd: "set_search_engine", engine: o.value })}
          >
            <span class="choice-dot" />
            <EngineLogo engine={o.value} />
            <span class="setting-text">
              <span class="setting-label">{o.label}</span>
              <span class="setting-note">{o.note}</span>
            </span>
          </button>
        )}
      </For>
      <For each={ui.settings.customEngines}>
        {(engine) => (
          <Show when={editing() === engine.id} fallback={<CustomRow engine={engine} onEdit={() => setEditing(engine.id)} />}>
            <EngineForm engine={engine} onDone={() => setEditing(null)} />
          </Show>
        )}
      </For>
      <Show
        when={editing() === "new"}
        fallback={
          <button class="choice engine-add" onClick={() => setEditing("new")}>
            <PlusIcon />
            <span class="setting-label">Add search engine</span>
          </button>
        }
      >
        <EngineForm onDone={() => setEditing(null)} />
      </Show>
    </div>
  );
}
