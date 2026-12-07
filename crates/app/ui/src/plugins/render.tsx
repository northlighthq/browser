// Draws a plugin's widget tree (components, sections 1 and 2): a literal tree the browser
// checked and resolved, so every text is set as text, never as markup; tones and sizes
// map to the theme's tokens; controls send only their key and value. The shapes reuse
// the component classes of the site cards (styles/sitecard.css).

import { For, type JSX, Match, Show, Switch } from "solid-js";
import type { PluginInput } from "../bindings/PluginInput";
import type { WidgetNode } from "../../../../plugins/bindings/WidgetNode";
import type { TextValue } from "../../../../plugins/bindings/TextValue";
import type { Bindable } from "../../../../plugins/bindings/Bindable";

/** The browser resolved every binding: anything else is drawn as missing. */
const MISSING = "—";

export const text = (value: TextValue | undefined): string => (typeof value === "string" ? value : MISSING);
const literal = <T,>(value: Bindable<T>, fallback: T): T =>
  typeof value === "object" && value !== null && !Array.isArray(value) && "bind" in value ? fallback : (value as T);

export type Act = (key: string, value: PluginInput) => void;

/** One node of a resolved tree. */
/** `owner` is the plugin's name, which a text field names while it has the focus. */
export function PluginNode(props: { node: WidgetNode; act: Act; owner: string }): JSX.Element {
  const n = props.node;
  const children = (nodes: WidgetNode[]) => (
    <For each={nodes}>{(child) => <PluginNode node={child} act={props.act} owner={props.owner} />}</For>
  );
  switch (n.kind) {
    case "stack":
      // `row` is the sidebar rows' class: a row of components is `cm-row`.
      return <div class={`cm-stack ${n.direction === "row" ? "cm-row" : "column"} gap-${n.gap}`}>{children(n.children)}</div>;
    case "grid":
      return (
        <div class="pw-grid" ref={(el) => el.style.setProperty("--columns", String(n.columns))}>
          {children(n.children)}
        </div>
      );
    case "divider":
      return <hr class="cm-divider" />;
    case "spacer":
      return <span class={`pw-spacer gap-${n.size}`} aria-hidden="true" />;
    case "text":
      return <p class={`cm-text tone-${n.tone} size-${n.size}`}>{text(n.text)}</p>;
    case "badge":
      return <span class={`cm-badge tone-${n.tone}`}>{text(n.text)}</span>;
    case "icon":
      // Package images are not drawn yet: an icon of a package file shows as a dot.
      return <span class={`pw-icon tone-${n.tone}`} data-icon={n.name ?? "asset"} aria-hidden="true" />;
    case "image":
      return <span class="pw-image" aria-label="Image (not shown)" />;
    case "progress":
    case "meter": {
      const value = literal(n.value, 0);
      const max = literal(n.max, 0);
      return (
        <div class={`cm-meter tone-${n.tone}`}>
          <Show when={n.label}>
            {(label) => (
              <div class="cm-meter-head">
                <span class="cm-meter-label">{text(label())}</span>
              </div>
            )}
          </Show>
          <div class="cm-meter-track" role="progressbar" aria-valuenow={value} aria-valuemax={max}>
            <span class="cm-meter-fill" ref={(el) => el.style.setProperty("--fill", String(max > 0 ? Math.min(1, value / max) : 0))} />
          </div>
        </div>
      );
    }
    case "sparkline":
    case "chart": {
      const values = n.kind === "sparkline" ? literal(n.values, []) : literal(n.series[0]?.values ?? [], []);
      const top = Math.max(1e-9, ...values.map(Math.abs));
      const points = values.map((v, i) => `${values.length > 1 ? (i / (values.length - 1)) * 100 : 50},${30 - (v / top) * 28}`).join(" ");
      return (
        <svg class={`pw-spark tone-${n.kind === "sparkline" ? n.tone : (n.series[0]?.tone ?? "neutral")}`} viewBox="0 0 100 32" preserveAspectRatio="none" aria-hidden="true">
          <polyline points={points} />
        </svg>
      );
    }
    case "number":
    case "time":
      // Resolved to text by the browser; a literal number is shown as it is.
      return <span class="cm-text">{String(literal(n.value, Number.NaN))}</span>;
    case "link":
      // Shown as text naming the address: a click never navigates from a widget yet.
      return (
        <span class="pw-link" title={n.url}>
          {text(n.label)}
        </span>
      );
    case "list":
      return <ul class="cm-list">{children(n.items)}</ul>;
    case "list_item":
      return (
        <li class="cm-item" data-key={n.key}>
          {children(n.children)}
        </li>
      );
    case "toggle":
      return (
        <label class="cm-toggle" classList={{ disabled: !literal(n.enabled, false) }} data-key={n.key}>
          <span class="cm-toggle-text">
            <span class="cm-toggle-label">{text(n.label)}</span>
            <span class="cm-toggle-note">{text(n.note)}</span>
          </span>
          <input
            type="checkbox"
            class="switch-input"
            checked={literal(n.on, false)}
            disabled={!literal(n.enabled, false)}
            onChange={(e) => props.act(n.key, { kind: "toggle", on: e.currentTarget.checked })}
          />
        </label>
      );
    case "button":
      return (
        <button
          class={`button cm-button ${n.tone === "accent" ? "primary" : `tone-${n.tone}`}`}
          data-key={n.key}
          onClick={() => props.act(n.key, { kind: "press" })}
        >
          {text(n.label)}
        </button>
      );
    case "select":
      return (
        <select class="pw-select" data-key={n.key} onChange={(e) => props.act(n.key, { kind: "select", option: e.currentTarget.value })}>
          <For each={n.options}>
            {(option) => (
              <option value={option.key} selected={option.key === literal(n.value, "")}>
                {option.label}
              </option>
            )}
          </For>
        </select>
      );
    case "text_input":
      return (
        <label class="pw-input-wrap">
          <input
            class="pw-input"
            data-key={n.key}
            placeholder={n.placeholder}
            maxLength={n.max}
            autocomplete="off"
            onKeyDown={(e) => {
              if (e.key === "Enter") props.act(n.key, { kind: "text", text: e.currentTarget.value });
            }}
          />
          <span class="pw-input-note">Typed text goes to {props.owner}</span>
        </label>
      );
    case "when":
    case "each":
      // Resolved away by the browser.
      return <span class="cm-text">{MISSING}</span>;
  }
}

/** A resolved tree, or a placeholder while the plugin has drawn none. */
export function PluginTree(props: { tree: WidgetNode | null | undefined; act: Act; owner: string; waiting: string }) {
  return (
    <Switch>
      <Match when={props.tree}>{(tree) => <PluginNode node={tree()} act={props.act} owner={props.owner} />}</Match>
      <Match when={!props.tree}>
        <p class="cm-text size-small tone-neutral pw-waiting">{props.waiting}</p>
      </Match>
    </Switch>
  );
}
