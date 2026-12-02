// What a plugin may do, on its page: its grants by capability (granting a sensitive
// one opens its hold-to-confirm sheet), the event kinds it listens to with their
// switches, and how much it read this session (audit counts of High and Critical
// capabilities). Mounted in the browser-owned area of the plugin's settings category.

import { For, Show } from "solid-js";
import type { UiInstalledPlugin } from "../bindings/UiInstalledPlugin";
import { plugins, refusal, runPlugin } from "./installed";

export function PluginConsent(props: { plugin: UiInstalledPlugin }) {
  const p = () => props.plugin;
  // A disabled plugin's grants can only be revoked; an off plugin's change as usual.
  const live = () => p().state !== "disabled";
  return (
    <div class="plugin-consent" data-plugin={p().id}>
      <Show when={refusal() && !plugins()?.card && !plugins()?.hold}>
        <p class="plugin-refusal" role="alert">
          {refusal()}
        </p>
      </Show>
      <Show when={p().grants.length > 0}>
        <h4 class="plugin-consent-title">What it may do</h4>
        <For each={p().grants}>
          {(grant) => (
            <label class="setting plugin-grant" data-capability={grant.capability} data-grade={grant.grade}>
              <span class="setting-text">
                <span class="setting-label">{grant.text}</span>
                <span class="setting-note">
                  <code>{grant.capability}</code> · {grant.grade}
                  {grant.required ? " · required" : ""}
                  {grant.sensitive ? " · asks with a hold to confirm" : ""}
                </span>
              </span>
              <input
                type="checkbox"
                class="switch-input"
                checked={grant.granted}
                disabled={!live() && !grant.granted}
                onChange={(e) => {
                  const granted = e.currentTarget.checked;
                  // The browser's state decides; the switch follows its next message.
                  e.currentTarget.checked = grant.granted;
                  void runPlugin({ do: "grant", plugin: p().id, capability: grant.capability, granted });
                }}
              />
            </label>
          )}
        </For>
      </Show>
      <Show when={p().events.length > 0}>
        <h4 class="plugin-consent-title">Events it listens to</h4>
        <For each={p().events}>
          {(event) => (
            <label class="setting plugin-event" data-kind={event.kind}>
              <span class="setting-text">
                <code class="setting-label">{event.kind}</code>
              </span>
              <input
                type="checkbox"
                class="switch-input"
                checked={event.on}
                onChange={(e) => {
                  const on = e.currentTarget.checked;
                  e.currentTarget.checked = event.on;
                  void runPlugin({ do: "switch", plugin: p().id, kind: event.kind, on });
                }}
              />
            </label>
          )}
        </For>
      </Show>
      <Show when={p().audit.length > 0}>
        <h4 class="plugin-consent-title">What it read this session</h4>
        <For each={p().audit}>
          {(count) => (
            <div class="setting plugin-audit" data-capability={count.capability}>
              <span class="setting-text">
                <code class="setting-label">{count.capability}</code>
                <span class="setting-note">
                  {count.last_hour} in the last hour, {count.session} this session
                </span>
              </span>
            </div>
          )}
        </For>
      </Show>
    </div>
  );
}
