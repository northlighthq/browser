// One settings category per plugin: the plugin's own settings, built from the schema
// the browser checked (every change is checked again there), then the browser's own
// area, which the plugin does not control: its state, its grants with switches to
// revoke them, its event switches and the hosts its settings name. An installed
// plugin's grants and events are its consent (`PluginConsent`): grades, a
// hold-to-confirm sheet for sensitive grants, switches kept in its install record and
// what it read this session.

import { createEffect, createRoot, For, onMount, Show } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { UiPlugin } from "../bindings/UiPlugin";
import type { UiPluginSetting } from "../bindings/UiPluginSetting";
import { BoxIcon } from "../components/icons";
import { PluginConsent } from "../plugins/consent";
import { plugins, runPlugin } from "../plugins/installed";
import { registerCategory, type SettingItem, type SettingsSection } from "./registry";

/** Plugins come after every built-in category (multiples of 10 below 1000). */
const PLUGIN_ORDER = 1000;

const STATES: Record<string, string> = {
  idle: "Idle: it starts when something it waits for happens",
  starting: "Starting",
  running: "Running",
  failed: "Stopped after a failure",
  off: "Turned off in Settings, Plugins",
  disabled: "Disabled",
};

/** The plugin's current entry, read on every render. */
const pluginOf = (id: string) => ui.plugins.find((p) => p.id === id);

function parsed(setting: UiPluginSetting): unknown {
  try {
    return JSON.parse(setting.value);
  } catch {
    return null;
  }
}

/** The schema's default of `setting`, which the browser sends with it. */
function fallback(setting: UiPluginSetting): unknown {
  return JSON.parse(setting.default);
}

function set(plugin: string, key: string, value: unknown) {
  send({ cmd: "plugin_setting", plugin, key, value: JSON.stringify(value) });
}

/** The item for one setting of `plugin`. */
function settingItem(plugin: string, s: UiPluginSetting): SettingItem {
  const id = `${s.key}`;
  const base = s.note ? { id, label: s.label, note: s.note } : { id, label: s.label };
  const current = () => pluginOf(plugin)?.settings.find((x) => x.key === s.key) ?? s;
  switch (s.kind) {
    case "bool":
      return {
        ...base,
        kind: "toggle",
        value: () => parsed(current()) === true,
        default: () => fallback(current()) === true,
        set: (on) => set(plugin, s.key, on),
      };
    case "enum":
      return {
        ...base,
        kind: "choice",
        layout: s.options.length > 3 ? "list" : "segmented",
        options: s.options.map((o) => ({ value: o.value, label: o.label })),
        value: () => String(parsed(current()) ?? ""),
        default: () => String(fallback(current())),
        set: (value) => set(plugin, s.key, value),
      };
    case "integer":
      return {
        ...base,
        kind: "range",
        min: s.min ?? 0,
        max: s.max ?? 0,
        step: s.step ?? 1,
        format: (n) => (s.unit ? `${n} ${s.unit}` : String(n)),
        value: () => Number(parsed(current()) ?? s.min ?? 0),
        default: () => Number(fallback(current())),
        set: (n) => set(plugin, s.key, Math.round(n)),
      };
    case "list":
      return {
        ...base,
        kind: "list",
        maxItems: s.maxItems ?? 100,
        input: s.item === "url" ? "url" : "text",
        value: () => {
          const v = parsed(current());
          return Array.isArray(v) ? v.map(String) : [];
        },
        default: () => {
          const v = fallback(current());
          return Array.isArray(v) ? v.map(String) : undefined;
        },
        set: (items) => set(plugin, s.key, items),
      };
    default:
      // `string`, `url` and `hotkey` are text; a hotkey is typed as the keyboard
      // settings write it.
      return {
        ...base,
        kind: "string",
        maxLength: s.maxLength ?? (s.kind === "url" ? 2048 : 64),
        input: s.kind === "url" ? "url" : "text",
        value: () => String(parsed(current()) ?? ""),
        default: () => String(fallback(current())),
        set: (text) => set(plugin, s.key, text),
      };
  }
}

/** The plugin's settings, grouped by section in the order the schema lists them. */
function ownSections(p: UiPlugin): SettingsSection[] {
  const sections: SettingsSection[] = [];
  for (const s of p.settings) {
    let section = sections.find((x) => x.title === (s.section ?? undefined));
    if (!section) {
      section = s.section ? { title: s.section, items: [] } : { items: [] };
      sections.push(section);
    }
    section.items.push(settingItem(p.id, s));
  }
  return sections;
}

/** The browser's area below the plugin's settings. */
function BrowserArea(props: { id: string }) {
  const p = () => pluginOf(props.id);
  const installed = () => plugins()?.plugins.find((i) => i.id === props.id);
  onMount(() => {
    // The audit counts change without a message; drawn again, the area asks for them.
    if (pluginOf(props.id)?.installed) void runPlugin({ do: "refresh" });
  });
  return (
    <Show when={p()}>
      {(p) => (
        <div class="plugin-area" data-plugin={p().id}>
          <div class="setting">
            <span class="setting-text">
              <span class="setting-label">State</span>
              <span class="setting-note plugin-state" data-state={p().state}>
                {STATES[p().state] ?? p().state}
                {p().reason ? `: ${p().reason}` : ""}
              </span>
            </span>
          </div>
          <div class="setting">
            <span class="setting-text">
              <span class="setting-label">Storage</span>
              <span class="setting-note">
                {p().storage === "session"
                  ? "Kept until the browser closes"
                  : p().storage === "local"
                    ? "Kept on this device"
                    : "Sealed with your keys; not available yet, so its requests are refused"}
              </span>
            </span>
          </div>
          <Show when={p().installed}>
            <Show when={installed()}>{(i) => <PluginConsent plugin={i()} />}</Show>
          </Show>
          <Show when={!p().installed && p().grants.length > 0}>
            <h3 class="settings-subtitle">Permissions</h3>
            <For each={p().grants}>
              {(g) => (
                <label class="setting">
                  <span class="setting-text">
                    <span class="setting-label">{g.capability}</span>
                    <Show when={g.sensitive}>
                      <span class="setting-note">Needs the consent of an installation</span>
                    </Show>
                  </span>
                  <input
                    type="checkbox"
                    class="switch-input"
                    data-capability={g.capability}
                    checked={g.granted}
                    disabled={g.sensitive}
                    onChange={(e) =>
                      send({ cmd: "plugin_grant", plugin: props.id, capability: g.capability, granted: e.currentTarget.checked })
                    }
                  />
                </label>
              )}
            </For>
          </Show>
          <Show when={!p().installed && p().events.length > 0}>
            <h3 class="settings-subtitle">Events it receives</h3>
            <For each={p().events}>
              {(ev) => (
                <label class="setting">
                  <span class="setting-text">
                    <span class="setting-label">{ev.kind}</span>
                  </span>
                  <input
                    type="checkbox"
                    class="switch-input"
                    data-event={ev.kind}
                    checked={ev.on}
                    onChange={(e) => send({ cmd: "plugin_event", plugin: props.id, kind: ev.kind, on: e.currentTarget.checked })}
                  />
                </label>
              )}
            </For>
          </Show>
          <Show when={p().lists.length > 0}>
            <h3 class="settings-subtitle">Lists and rules</h3>
            <For each={p().lists}>
              {(list) => (
                <label class="setting plugin-list" data-list={list.key}>
                  <span class="setting-text">
                    <span class="setting-label">{list.title}</span>
                    <span class="setting-note">
                      {list.key.startsWith("lists/") ? "Filter list" : "Request rules"}
                      {list.granted ? "" : ` · applies once ${p().name} may use ${list.capability}`}
                    </span>
                  </span>
                  <input
                    type="checkbox"
                    class="switch-input"
                    checked={list.on}
                    onChange={(e) => {
                      const on = e.currentTarget.checked;
                      // The browser's state decides; the switch follows its next message.
                      e.currentTarget.checked = list.on;
                      send({ cmd: "plugin_list", plugin: props.id, key: list.key, on });
                    }}
                  />
                </label>
              )}
            </For>
          </Show>
          <Show when={p().hotkeys.length > 0}>
            <h3 class="settings-subtitle">Shortcuts it suggests</h3>
            <For each={p().hotkeys}>
              {(hotkey) => (
                <label class="setting plugin-hotkey" data-hotkey={hotkey.command}>
                  <span class="setting-text">
                    <span class="setting-label">{hotkey.title}</span>
                    <span class="setting-note">
                      <kbd>{hotkey.chord}</kbd>
                      {hotkey.problem ? ` · ${hotkey.problem}` : ""}
                    </span>
                  </span>
                  <input
                    type="checkbox"
                    class="switch-input"
                    checked={hotkey.on}
                    disabled={!hotkey.on && hotkey.problem !== null}
                    onChange={(e) => {
                      const on = e.currentTarget.checked;
                      // The browser's state decides; the switch follows its next message.
                      e.currentTarget.checked = hotkey.on;
                      send({ cmd: "plugin_hotkey", plugin: props.id, command: hotkey.command, on });
                    }}
                  />
                </label>
              )}
            </For>
          </Show>
          <Show when={p().pieces.length > 0}>
            <h3 class="settings-subtitle">Parts of the browser it draws</h3>
            <For each={p().pieces}>
              {(piece) => (
                <label class="setting plugin-piece" data-piece={piece.piece}>
                  <span class="setting-text">
                    <span class="setting-label">{piece.label[0]?.toUpperCase() + piece.label.slice(1)}</span>
                    <span class="setting-note">
                      {!piece.available
                        ? "The browser does not let plugins draw it yet"
                        : piece.drawn
                          ? `Drawn by ${p().name} instead of the browser`
                          : piece.accepted
                            ? "Accepted; not drawn while replacements are off or in safe mode"
                            : "The browser draws it"}
                    </span>
                  </span>
                  <input
                    type="checkbox"
                    class="switch-input"
                    checked={piece.accepted}
                    disabled={!piece.available && !piece.accepted}
                    onChange={(e) => {
                      const accepted = e.currentTarget.checked;
                      // The browser's state decides; the switch follows its next message.
                      e.currentTarget.checked = piece.accepted;
                      send({ cmd: "plugin_piece", plugin: props.id, piece: piece.piece, accepted });
                    }}
                  />
                </label>
              )}
            </For>
          </Show>
          <Show when={p().hosts.length > 0}>
            <h3 class="settings-subtitle">Servers from its settings</h3>
            <For each={p().hosts}>
              {(h) => (
                <div class="setting" data-host={h.host}>
                  <span class="setting-text">
                    <span class="setting-label">{h.host}</span>
                    <span class="setting-note">
                      {h.allowed === null
                        ? `Allow ${p().name} to connect to ${h.host}?`
                        : h.allowed
                          ? "Allowed"
                          : "Refused"}
                    </span>
                  </span>
                  <div class="setting-row">
                    <Show when={h.allowed !== true}>
                      <button class="button primary" onClick={() => send({ cmd: "plugin_host", plugin: props.id, host: h.host, allow: true })}>
                        Allow
                      </button>
                    </Show>
                    <Show when={h.allowed !== false}>
                      <button class="button" onClick={() => send({ cmd: "plugin_host", plugin: props.id, host: h.host, allow: false })}>
                        Refuse
                      </button>
                    </Show>
                  </div>
                </div>
              )}
            </For>
          </Show>
        </div>
      )}
    </Show>
  );
}

function sectionsOf(id: string): SettingsSection[] {
  const p = pluginOf(id);
  if (!p) return [];
  const problems: SettingItem[] = [p.settingsError, p.message]
    .filter((m): m is string => !!m)
    .map((m, i) => ({
      kind: "custom",
      id: `problem-${i}`,
      label: "Problem",
      render: () => (
        <div class="setting" role="alert">
          <span class="setting-error">{m}</span>
        </div>
      ),
    }));
  return [
    ...(problems.length ? [{ items: problems }] : []),
    ...ownSections(p),
    {
      title: "Managed by the browser",
      items: [{ kind: "custom", id: "browser-area", label: "Managed by the browser", render: () => <BrowserArea id={id} /> }],
    },
  ];
}

const registered = new Map<string, () => void>();

// Registers a category for each plugin the browser reports, and removes the
// categories of plugins that are gone. Lives as long as the page.
createRoot(() => createEffect(() => {
  const ids = new Set(ui.plugins.map((p) => p.id));
  for (const [id, remove] of registered) {
    if (!ids.has(id)) {
      remove();
      registered.delete(id);
    }
  }
  ui.plugins.forEach((p, i) => {
    if (registered.has(p.id)) return;
    registered.set(
      p.id,
      registerCategory({
        id: `plugin:${p.id}`,
        title: p.name,
        description: `Settings of the plugin ${p.id}.`,
        icon: BoxIcon,
        order: PLUGIN_ORDER + i,
        sections: () => sectionsOf(p.id),
      }),
    );
  });
}));
