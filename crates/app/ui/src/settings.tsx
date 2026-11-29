// The settings: shown over the whole window (the browser hides the pages while they are
// open, see `show_settings` in shell.rs). Every change applies at once and is saved.
//
// Only interface and browsing preferences are here. Security settings (sandbox, process
// flags, the startup guard) are never read from the profile, which other programs can
// write, so they have no place in this page.

import { createSignal, For, type JSX, Show } from "solid-js";
import type { SearchEngine } from "./bindings/SearchEngine";
import { send } from "./bridge";
import { BackIcon } from "./icons";
import { ui } from "./store";

const ENGINES: { id: SearchEngine; name: string; note: string }[] = [
  { id: "duck_duck_go", name: "DuckDuckGo", note: "No search history kept" },
  { id: "brave", name: "Brave Search", note: "Own independent index" },
  { id: "startpage", name: "Startpage", note: "Google results without tracking" },
  { id: "ecosia", name: "Ecosia", note: "Bing results, funds tree planting" },
  { id: "google", name: "Google", note: "Tracks searches to your account" },
  { id: "bing", name: "Bing", note: "Microsoft" },
];

/** Smallest memory budget, in MiB; matches `settings::MIN_MEMORY_BUDGET_MB`. */
const MIN_BUDGET_MB = 128;

export const closeSettings = () => send({ cmd: "set_settings_open", open: false });

function Section(props: { title: string; children: JSX.Element }) {
  return (
    <section class="settings-section">
      <h2>{props.title}</h2>
      {props.children}
    </section>
  );
}

function Toggle(props: { label: string; note?: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <label class="setting">
      <span class="setting-text">
        <span class="setting-label">{props.label}</span>
        <Show when={props.note}>
          <span class="setting-note">{props.note}</span>
        </Show>
      </span>
      <input type="checkbox" class="switch-input" checked={props.checked} onChange={(e) => props.onChange(e.currentTarget.checked)} />
    </label>
  );
}

const THEMES = ["dark", "light", "system"] as const;
const THEME_NAMES: Record<(typeof THEMES)[number], string> = { dark: "Dark", light: "Light", system: "System" };

function ThemePicker() {
  const current = () => (ui.settings.followSystem ? "system" : ui.light ? "light" : "dark");
  const choose = (theme: "dark" | "light" | "system") => {
    if (theme === "system") {
      send({ cmd: "set_follow_system_theme", follow: true });
      send({ cmd: "set_theme", light: !matchMedia("(prefers-color-scheme: dark)").matches });
    } else {
      send({ cmd: "set_follow_system_theme", follow: false });
      send({ cmd: "set_theme", light: theme === "light" });
    }
  };
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Theme</span>
      </span>
      <div class="segmented" role="radiogroup" aria-label="Theme">
        <For each={THEMES}>
          {(theme) => (
            <button
              class="segment"
              classList={{ selected: current() === theme }}
              role="radio"
              aria-checked={current() === theme}
              onClick={() => choose(theme)}
            >
              {THEME_NAMES[theme]}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}

function DownloadFolder() {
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
    send({ cmd: "set_download_dir", path });
  };
  return (
    <div class="setting column">
      <span class="setting-text">
        <span class="setting-label">Download folder</span>
        <span class="setting-note">{ui.settings.customDownloadDir ? "Chosen here" : "The system's download folder"}</span>
      </span>
      <Show
        when={editing()}
        fallback={
          <div class="setting-row">
            <code class="path" title={ui.settings.downloadDir}>
              {ui.settings.downloadDir || "No download folder"}
            </code>
            <button class="button" onClick={() => setEditing(true)}>
              Change
            </button>
            <Show when={ui.settings.customDownloadDir}>
              <button class="button" onClick={() => send({ cmd: "set_download_dir", path: null })}>
                Use system folder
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
            value={ui.settings.downloadDir}
            aria-label="Download folder"
            onKeyDown={(e) => {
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

function MemoryBudget(props: { mib: number }) {
  const [draft, setDraft] = createSignal(props.mib);
  const commit = () => {
    const value = Math.max(MIN_BUDGET_MB, Math.round(draft()));
    send({ cmd: "set_memory_budget", mib: value });
  };
  return (
    <div class="setting column">
      <span class="setting-text">
        <span class="setting-label">Memory budget</span>
        <span class="setting-note">
          Above it, background tabs are compressed in memory and then unloaded, least recently used first.
        </span>
      </span>
      <div class="setting-row">
        <input
          type="range"
          class="range"
          min={MIN_BUDGET_MB}
          max={8192}
          step={128}
          value={draft()}
          aria-label="Memory budget in MiB"
          onInput={(e) => setDraft(Number(e.currentTarget.value))}
          onChange={commit}
        />
        <span class="range-value">{draft() >= 1024 ? `${(draft() / 1024).toFixed(1)} GiB` : `${draft()} MiB`}</span>
        <button class="button" onClick={() => send({ cmd: "set_memory_budget", mib: null })}>
          Default
        </button>
      </div>
    </div>
  );
}

export function SettingsView() {
  return (
    <div class="settings" role="dialog" aria-label="Settings" onKeyDown={(e) => e.key === "Escape" && closeSettings()}>
      <header class="settings-header">
        <button class="icon" title="Back to the pages (Esc)" aria-label="Close settings" onClick={closeSettings}>
          <BackIcon />
        </button>
        <h1>Settings</h1>
      </header>
      <div class="settings-body">
        <Section title="Appearance">
          <ThemePicker />
          <Toggle label="Compact sidebar" note="Icons only" checked={ui.compact} onChange={(on) => send({ cmd: "set_compact", compact: on })} />
        </Section>
        <Section title="Search">
          <div class="choices" role="radiogroup" aria-label="Search engine">
            <For each={ENGINES}>
              {(engine) => (
                <button
                  class="choice"
                  classList={{ selected: ui.settings.search === engine.id }}
                  role="radio"
                  aria-checked={ui.settings.search === engine.id}
                  onClick={() => send({ cmd: "set_search_engine", engine: engine.id })}
                >
                  <span class="choice-dot" />
                  <span class="setting-text">
                    <span class="setting-label">{engine.name}</span>
                    <span class="setting-note">{engine.note}</span>
                  </span>
                </button>
              )}
            </For>
          </div>
        </Section>
        <Section title="Downloads">
          <DownloadFolder />
        </Section>
        <Section title={ui.settings.memoryBudgetMb === null ? "Blocking" : "Blocking and memory"}>
          <Toggle
            label="Block ads and trackers"
            note="EasyList and EasyPrivacy, at the network level"
            checked={ui.settings.adBlocking}
            onChange={(on) => send({ cmd: "set_ad_blocking", enabled: on })}
          />
          <Show when={ui.settings.memoryBudgetMb} keyed>
            {(mib) => <MemoryBudget mib={mib} />}
          </Show>
        </Section>
      </div>
    </div>
  );
}
