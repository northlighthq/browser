// Settings, Plugins: install a package file, marketplaces (`marketplaces.tsx`), the installed plugins (state, updates,
// roll back, uninstall, and a link to the plugin's own category, where its grants,
// events and audit counts are) and what the browser noticed about them. The install
// card and hold-to-confirm sheets are drawn by the settings view (`PluginSheets`).

import { createSignal, For, onMount, Show } from "solid-js";
import { ui } from "../app/store";
import type { UiInstalledPlugin } from "../bindings/UiInstalledPlugin";
import { WarningIcon } from "../components/icons";
import { registerBrowserPage, type SettingsSection } from "../settings/registry";
import { showSettingsCategory } from "../settings/view";
import { plugins, refusal, runPlugin } from "./installed";
import { Marketplaces } from "./marketplaces";

const [confirming, setConfirming] = createSignal<string | null>(null);

const STATE_LABELS: Record<string, string> = { on: "On", off: "Off", disabled: "Disabled", waiting: "Waiting" };

function PluginPage(props: { plugin: UiInstalledPlugin }) {
  const p = () => props.plugin;
  return (
    <section class="plugin-page" data-plugin={p().id} data-state={p().state}>
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">
            {p().name} <span class="plugin-card-version">{p().version}</span>
          </span>
          <span class="setting-note">
            {p().publisher ? `${p().publisher} · ` : ""}key <code>{p().fingerprint}</code> · {STATE_LABELS[p().state] ?? p().state}
          </span>
          <Show when={p().reason}>{(why) => <span class="setting-error plugin-reason">{why()}</span>}</Show>
        </span>
        <Show when={p().state !== "disabled" || p().reason?.includes("turned off")}>
          <input
            type="checkbox"
            class="switch-input plugin-enabled"
            aria-label={`${p().name} on`}
            checked={p().state === "on" || p().state === "waiting"}
            onChange={(e) => {
              const on = e.currentTarget.checked;
              e.currentTarget.checked = p().state === "on" || p().state === "waiting";
              void runPlugin({ do: "enable", plugin: p().id, on });
            }}
          />
        </Show>
      </div>
      <Show when={ui.plugins.some((r) => r.id === p().id)}>
        <div class="setting">
          <span class="setting-text">
            <span class="setting-label">Permissions and settings</span>
            <span class="setting-note">What it may do, the events it gets and what it read this session</span>
          </span>
          <button class="button plugin-open-category" onClick={() => showSettingsCategory(`plugin:${p().id}`)}>
            Open
          </button>
        </div>
      </Show>
      <label class="setting">
        <span class="setting-text">
          <span class="setting-label">Check for updates</span>
          <span class="setting-note">
            Off by default. The browser does not check for updates yet: choose a newer package file to update
          </span>
        </span>
        <input
          type="checkbox"
          class="switch-input"
          checked={p().auto_update}
          onChange={(e) => void runPlugin({ do: "auto_update", plugin: p().id, on: e.currentTarget.checked })}
        />
      </label>
      <div class="setting-row plugin-actions">
        <Show when={p().previous}>
          {(version) => (
            <button class="button" onClick={() => runPlugin({ do: "roll_back", plugin: p().id })}>
              Roll back to {version()}
            </button>
          )}
        </Show>
        <Show
          when={confirming() === p().id}
          fallback={
            <button class="button danger plugin-uninstall" onClick={() => setConfirming(p().id)}>
              Uninstall
            </button>
          }
        >
          <span class="setting-note">Its data is deleted.</span>
          <button class="button" onClick={() => setConfirming(null)}>
            Keep
          </button>
          <button
            class="button danger plugin-uninstall-confirm"
            onClick={() => {
              setConfirming(null);
              void runPlugin({ do: "uninstall", plugin: p().id });
            }}
          >
            Uninstall and delete its data
          </button>
        </Show>
      </div>
    </section>
  );
}

/** What the browser last noticed about plugins (installs refused, updates, the seal),
 * on both pages of the Plugins section: where a package was chosen and where the
 * plugins are listed. */
function PluginNotices() {
  return <For each={plugins()?.notices ?? []}>{(text) => <p class="setting-note plugin-notice">{text}</p>}</For>;
}

/** The installed plugins, and what the browser noticed about them. */
function InstalledPlugins() {
  onMount(() => void runPlugin({ do: "refresh" }));
  return (
    <div class="plugins-category">
      <Show when={plugins()?.undetectable}>
        <div class="flow-result warning plugin-undetectable" role="status">
          <WarningIcon />
          <span class="setting-note">
            Changes made to your plugins by other programs cannot be detected. Set up a keyring under Passwords & keys to
            detect them.
          </span>
        </div>
      </Show>
      <PluginNotices />
      <For
        each={plugins()?.plugins ?? []}
        fallback={
          <div class="setting plugin-empty">
            <span class="setting-text">
              <span class="setting-label">No plugin is installed</span>
              <span class="setting-note">Install one from a package file or a marketplace</span>
            </span>
            <button class="button" onClick={() => showSettingsCategory("add-plugins")}>
              Install…
            </button>
          </div>
        }
      >
        {(plugin) => <PluginPage plugin={plugin} />}
      </For>
    </div>
  );
}

/** Ways to add plugins: a package file, or a marketplace's list. */
function AddPlugins() {
  return (
    <>
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">Install a plugin</span>
          <span class="setting-note">From a package file; you see what it asks for before anything is installed</span>
        </span>
        <button class="button" id="plugin-choose" onClick={() => runPlugin({ do: "open" })}>
          Choose a file…
        </button>
      </div>
      <Show when={refusal() && !plugins()?.card && !plugins()?.hold}>
        <p class="plugin-refusal" role="alert">
          {refusal()}
        </p>
      </Show>
      <PluginNotices />
      <Marketplaces />
    </>
  );
}

// Read no state: the settings view draws a category's items again whenever what its
// `sections` read changes, which would end a hold in progress.
const INSTALLED: SettingsSection[] = [
  { items: [{ kind: "custom", id: "plugins", label: "Installed plugins", render: () => <InstalledPlugins /> }] },
];
const ADD: SettingsSection[] = [
  { items: [{ kind: "custom", id: "plugins-add", label: "Install a plugin", render: () => <AddPlugins /> }] },
];

registerBrowserPage("plugins", {
  description: "Plugins and themes you installed, and what each may do.",
  sections: () => INSTALLED,
});

registerBrowserPage("add-plugins", {
  description: "From a package file or a marketplace. You see what a plugin asks for before anything is installed.",
  sections: () => ADD,
});
