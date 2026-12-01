// The component model (components.rs): stacks, text, badges, meters, lists, toggles and
// buttons the browser describes as data, drawn here.

import { For, type JSX, Show } from "solid-js";
import type { Node } from "../../bindings/Node";
import { send } from "../../app/bridge";
import { CountUp } from "./parts";

/**
 * Draws a component tree of a section (docs/plugins.md, section 10.2), validated by the
 * browser. Text is set as text, tones map to the theme's tokens, and switches and
 * buttons send only their key.
 */
export function Component(props: { node: Node; section: string; token: number; index?: number }): JSX.Element {
  const act = (key: string, on: boolean | null) => send({ cmd: "site_card_action", card: props.token, section: props.section, key, on });
  const n = props.node;
  switch (n.kind) {
    case "stack":
      return (
        <div class={`cm-stack ${n.direction} gap-${n.gap}`}>
          <For each={n.children}>{(child) => <Component node={child} section={props.section} token={props.token} />}</For>
        </div>
      );
    case "divider":
      return <hr class="cm-divider" />;
    case "text":
      return <p class={`cm-text tone-${n.tone} size-${n.size}`}>{n.text}</p>;
    case "badge":
      return <span class={`cm-badge tone-${n.tone}`}>{n.text}</span>;
    case "meter":
      return (
        <div class={`cm-meter tone-${n.tone}`}>
          <div class="cm-meter-head">
            <span class="cm-meter-label" title={n.label}>
              {n.label}
            </span>
            <span class="cm-meter-value">
              <CountUp value={n.value} />
            </span>
          </div>
          <div class="cm-meter-track">
            {/* CSSOM properties are allowed by the page's Content-Security-Policy. */}
            <span
              class="cm-meter-fill"
              ref={(el) => {
                el.style.setProperty("--fill", String(n.max > 0 ? n.value / n.max : 0));
                el.style.setProperty("--i", String(props.index ?? 0));
              }}
            />
          </div>
          <Show when={n.tags.length > 0}>
            <div class="cm-meter-tags">
              <For each={n.tags}>{(tag) => <span class="cm-tag">{tag}</span>}</For>
            </div>
          </Show>
        </div>
      );
    case "list":
      return (
        <ul class="cm-list">
          <For each={n.items}>
            {(item, i) => (
              <li class="cm-item" data-key={item.key}>
                <For each={item.children}>
                  {(child) => <Component node={child} section={props.section} token={props.token} index={i()} />}
                </For>
              </li>
            )}
          </For>
        </ul>
      );
    case "toggle":
      return (
        <label class="cm-toggle" classList={{ disabled: !n.enabled }} data-key={n.key}>
          <span class="cm-toggle-text">
            <span class="cm-toggle-label">{n.label}</span>
            <Show when={n.note}>
              <span class="cm-toggle-note">{n.note}</span>
            </Show>
          </span>
          <input type="checkbox" class="switch-input" checked={n.on} disabled={!n.enabled} onChange={(e) => act(n.key, e.currentTarget.checked)} />
        </label>
      );
    case "button":
      return (
        <button class={`button cm-button tone-${n.tone}`} data-key={n.key} onClick={() => act(n.key, null)}>
          {n.label}
        </button>
      );
  }
}
