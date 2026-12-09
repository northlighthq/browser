// One entry in the settings' sidebar per plugin, below the browser's own sections: the
// plugin's own settings, built from the schema the browser checked (every change is
// checked again there), on one page or on the pages of its categories (tree.ts), and on
// its first page the browser's own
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
import { PuzzleIcon } from "../components/icons";
import { PluginConsent } from "../plugins/consent";
import { plugins, runPlugin } from "../plugins/installed";
import { registerPage, registerSidebarSection, type SettingItem, type SettingsSection } from "./registry";
import { PLUGIN_ORDER } from "./tree";


const STATES: Record<string, string> = {
  idle: "Idle: it starts when something it waits for happens",
  starting: "Starting",
  running: "Running",
  failed: "Stopped after a failure",
  off: "Turned off in Settings, Plugins",
  disabled: "Disabled",
  waiting: "Not started",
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

/** The plugin's settings on `page` (all of them when null), grouped by section in the
 * order the schema lists them. */
function ownSections(p: UiPlugin, page: string | null): SettingsSection[] {
  const sections: SettingsSection[] = [];
  for (const s of p.settings) {
    if (page !== null && s.page !== page) continue;
    let section = sections.find((x) => x.title === (s.section ?? undefined));
    if (!section) {
      section = s.section ? { title: s.section, items: [] } : { items: [] };
      sections.push(section);
    }
    section.items.push(settingItem(p.id, s));
  }
  return sections;
}

/** Whether `p` holds `containers.protected`, so protected containers can be allowed for it. */
const seesProtected = (p: UiPlugin) => p.grants.some((g) => g.capability === "containers.protected" && g.granted);

/**
 * The protected containers, each with a switch that lets the plugin see it (ADR 0065);
 * the same switches as in each container's settings. None is on until the user turns it on.
 */
function ProtectedContainers(props: { plugin: UiPlugin }) {
  const p = () => props.plugin;
  const containers = () => ui.containers.filter((c) => c.keyring);
  return (
    <>
      <h3 class="settings-subtitle">Protected containers it sees</h3>
      <Show when={containers().length > 0} fallback={<p class="setting-note">You have no protected container.</p>}>
        <For each={containers()}>
          {(c) => {
            const allowed = () => p().containers.includes(c.id);
            return (
              <label class="setting plugin-container" data-container={c.id}>
                <span class="setting-text">
                  <span class="setting-label">{c.name}</span>
                  <span class="setting-note">
                    {allowed() ? `Its tabs and downloads exist for ${p().name}` : `Hidden from ${p().name}`}
                  </span>
                </span>
                <input
                  type="checkbox"
                  class="switch-input"
                  checked={allowed()}
                  onChange={(e) => {
                    const on = e.currentTarget.checked;
                    // The browser's state decides; the switch follows its next message.
                    e.currentTarget.checked = allowed();
                    send({ cmd: "plugin_container", plugin: p().id, container: c.id, allowed: on });
                  }}
                />
              </label>
            );
          }}
        </For>
      </Show>
    </>
  );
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
          <Show when={seesProtected(p())}>
            <ProtectedContainers plugin={p()} />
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

/** Why the plugin's settings cannot be changed, or why its last change was refused:
 * shown at the top of each of its pages. */
function problemsOf(p: UiPlugin): SettingsSection[] {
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
  return problems.length ? [{ items: problems }] : [];
}

/** The browser's area, which the plugin does not control. */
const browserSection = (id: string): SettingsSection => ({
  title: "Managed by the browser",
  items: [{ kind: "custom", id: "browser-area", label: "Managed by the browser", render: () => <BrowserArea id={id} /> }],
});

/** The plugin's first page: its settings and the browser's area, or with categories its
 * Overview, the browser's area alone. */
function firstPage(id: string): SettingsSection[] {
  const p = pluginOf(id);
  if (!p) return [];
  const own = p.categories.length ? [] : ownSections(p, null);
  return [...problemsOf(p), ...own, browserSection(id)];
}

/** One of the plugin's own pages, in a schema with categories. */
function ownPage(id: string, page: string): SettingsSection[] {
  const p = pluginOf(id);
  return p ? [...problemsOf(p), ...ownSections(p, page)] : [];
}

/** What a plugin's entry depends on: its name and its categories. Registered again when
 * it changes (a plugin reloaded with another schema). */
const shapeOf = (p: UiPlugin) => JSON.stringify([p.name, p.categories]);

const registered = new Map<string, { shape: string; remove: () => void }>();

/** Registers the plugin's entry in the sidebar and its pages; returns what removes them. */
function register(p: UiPlugin, order: number): () => void {
  const section = `plugin:${p.id}`;
  const removers = [
    registerSidebarSection({ id: section, title: p.name, icon: () => <PuzzleIcon />, order, plugin: true }),
    registerPage({
      id: section,
      section,
      title: p.categories.length ? "Overview" : p.name,
      description: `Settings of the plugin ${p.id}.`,
      order: 0,
      sections: () => firstPage(p.id),
    }),
  ];
  let at = 1;
  for (const category of p.categories) {
    for (const page of category.pages) {
      removers.push(
        registerPage({
          id: `${section}:${page.id}`,
          section,
          title: page.title,
          category: category.title,
          order: at++,
          sections: () => ownPage(p.id, page.id),
        }),
      );
    }
  }
  return () => removers.forEach((remove) => remove());
}

// Registers an entry for each plugin the browser reports, again when its name or
// categories change, and removes the entries of plugins that are gone. Lives as long as
// the page.
createRoot(() =>
  createEffect(() => {
    const ids = new Set(ui.plugins.map((p) => p.id));
    for (const [id, entry] of registered) {
      if (!ids.has(id)) {
        entry.remove();
        registered.delete(id);
      }
    }
    ui.plugins.forEach((p, i) => {
      const shape = shapeOf(p);
      const entry = registered.get(p.id);
      if (entry?.shape === shape) return;
      entry?.remove();
      registered.set(p.id, { shape, remove: register(p, PLUGIN_ORDER + i) });
    });
  }),
);
