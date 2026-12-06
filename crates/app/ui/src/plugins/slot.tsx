// Where plugins' widgets show: one slot per placement the browser draws (sidebar top
// and bottom, compact rail, footer, status line, title bar). Every copy is drawn inside
// a frame that names its plugin, which the plugin cannot draw over or leave out. In
// layout mode each frame shows its handles (size, place, remove) and the widget
// library lists what can be placed.

import { For, Show } from "solid-js";
import type { UiPluginWidget } from "../bindings/UiPluginWidget";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { PuzzleIcon } from "../components/icons";
import { PluginTree } from "./render";
import { act, layoutMode, setLayoutMode, trees } from "./state";

/** The names the browser gives placements, in the words the library shows. */
const PLACE_NAMES: Record<string, string> = {
  "sidebar.top": "Sidebar, top",
  "sidebar.bottom": "Sidebar, bottom",
  "sidebar.compact": "Compact sidebar",
  footer: "Footer",
  status: "Status line",
  "titlebar.leading": "Title bar, left",
  "titlebar.trailing": "Title bar, right",
  "newtab.grid": "New tab page",
};
const placeName = (name: string) => PLACE_NAMES[name] ?? name;

/** One placed copy in its frame. */
export function PluginFrame(props: { copy: UiPluginWidget }) {
  const copy = () => props.copy;
  const placements = () => ui.pluginWidgets.library.find((o) => o.plugin === copy().plugin && o.widget === copy().widget)?.placements ?? [];
  return (
    <section
      class={`plugin-frame size-${copy().size}`}
      data-plugin={copy().plugin}
      data-widget={copy().widget}
      data-instance={copy().instanceKey}
      aria-label={`${copy().title}, from ${copy().pluginName}`}
    >
      <header class="plugin-frame-head" title={`${copy().title} from the plugin ${copy().pluginName} (${copy().plugin})`}>
        <span class="plugin-frame-mark" aria-hidden="true">
          <PuzzleIcon size={12} />
        </span>
        <span class="plugin-frame-name">{copy().pluginName}</span>
        <Show when={copy().development}>
          <span class="plugin-frame-dev">development</span>
        </Show>
      </header>
      <div class="plugin-body">
        <Show
          when={!copy().disabled}
          fallback={
            <p class="cm-text size-small tone-danger" data-disabled>
              Turned off: {copy().disabled}
            </p>
          }
        >
          <PluginTree
            tree={trees[copy().instanceKey]}
            act={(key, value) => act(copy().instanceKey, key, value)}
            owner={copy().pluginName}
            waiting="Loading…"
          />
        </Show>
      </div>
      <Show when={layoutMode()}>
        <div class="plugin-handles">
          <select
            class="pw-select"
            aria-label="Size"
            onChange={(e) => send({ cmd: "change_plugin_widget", instance_key: copy().instanceKey, placement: copy().placement, size: e.currentTarget.value })}
          >
            <For each={copy().sizes}>
              {(size) => (
                <option value={size} selected={size === copy().size}>
                  {size}
                </option>
              )}
            </For>
          </select>
          <select
            class="pw-select"
            aria-label="Place"
            onChange={(e) => {
              const [placement = "", size = ""] = e.currentTarget.value.split("|");
              send({ cmd: "change_plugin_widget", instance_key: copy().instanceKey, placement, size });
            }}
          >
            <For each={placements()}>
              {([placement, sizes]) => (
                <option value={`${placement}|${sizes.includes(copy().size) ? copy().size : sizes[0]}`} selected={placement === copy().placement}>
                  {placeName(placement)}
                </option>
              )}
            </For>
          </select>
          <button class="button" data-remove onClick={() => send({ cmd: "remove_plugin_widget", instance_key: copy().instanceKey })}>
            Remove
          </button>
        </div>
      </Show>
    </section>
  );
}

/** The copies placed in `placement`. */
export function PluginSlot(props: { placement: string }) {
  const copies = () => ui.pluginWidgets.widgets.filter((w) => w.placement === props.placement);
  return (
    <Show when={copies().length > 0}>
      <div class={`plugin-slot slot-${props.placement.replace(".", "-")}`} data-placement={props.placement}>
        <For each={copies()}>{(copy) => <PluginFrame copy={copy} />}</For>
      </div>
    </Show>
  );
}

/** The widget library, shown in layout mode: every widget of the loaded plugins. */
export function WidgetLibrary() {
  return (
    <Show when={layoutMode()}>
      <section class="widget-library" aria-label="Widget library">
        <header class="widget-library-head">
          <span>Widgets</span>
          <button class="button" onClick={() => setLayoutMode(false)}>
            Done
          </button>
        </header>
        <Show when={ui.pluginWidgets.library.length > 0} fallback={<p class="cm-text size-small">No plugin offers widgets.</p>}>
          <ul class="widget-library-list">
            <For each={ui.pluginWidgets.library}>
              {(offer) => (
                <li class="widget-offer" data-plugin={offer.plugin} data-widget={offer.widget}>
                  <span class="widget-offer-title">{offer.title}</span>
                  <span class="widget-offer-plugin">{offer.pluginName}</span>
                  <Show when={offer.available} fallback={<span class="cm-text size-small">Placed</span>}>
                    <select
                      class="pw-select"
                      aria-label={`Add ${offer.title}`}
                      onChange={(e) => {
                        const [placement = "", size = ""] = e.currentTarget.value.split("|");
                        if (placement) send({ cmd: "place_plugin_widget", plugin: offer.plugin, widget: offer.widget, placement, size });
                        e.currentTarget.value = "";
                      }}
                    >
                      <option value="">Add to…</option>
                      <For each={offer.placements}>{([placement, sizes]) => <option value={`${placement}|${sizes[0]}`}>{placeName(placement)}</option>}</For>
                    </select>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
        {/* The new tab page draws its copies itself, from their last trees: here they can
            be resized, moved and removed. */}
        <Show when={ui.pluginWidgets.widgets.some((w) => w.placement === "newtab.grid")}>
          <h3 class="widget-library-subtitle">On the new tab page</h3>
          <PluginSlot placement="newtab.grid" />
        </Show>
      </section>
    </Show>
  );
}
