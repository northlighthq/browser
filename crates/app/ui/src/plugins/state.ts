// Plugins' pieces of the interface: the trees of placed widget copies, the layout mode
// in which the user places, moves, resizes and removes copies, and the menus plugins
// open from their controls. Every tree here was checked and resolved by the browser
// (plugin_widgets.rs); this page only draws it.

import { createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import type { PluginInput } from "../bindings/PluginInput";
import type { UiPluginMenu } from "../bindings/UiPluginMenu";
import type { UiPluginTree } from "../bindings/UiPluginTree";
import type { WidgetNode } from "../../../../plugins/bindings/WidgetNode";
import { send } from "../app/bridge";
import { topBarDoc } from "../layout/topbar";

/** Per copy (instance key), its last tree; missing while the plugin has drawn none. */
export const [trees, setTrees] = createStore<Record<string, WidgetNode | null>>({});

/** Layout mode: copies show their handles and the widget library is open. */
export const [layoutMode, setLayoutMode] = createSignal(false);

export function onPluginTree(message: UiPluginTree) {
  // Reconciled into the tree drawn before, so a patch keeps what did not change (a
  // text field's focus and contents).
  if (message.tree && trees[message.instanceKey]) setTrees(message.instanceKey, reconcile(message.tree));
  else setTrees(message.instanceKey, message.tree);
}

/** A control of copy `instanceKey` was used. */
export function act(instanceKey: string, key: string, value: PluginInput) {
  send({ cmd: "plugin_action", instance_key: instanceKey, modal: null, key, value });
}

const rect = (el: Element): [number, number, number, number] => {
  const r = el.getBoundingClientRect();
  return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
};

/**
 * A plugin opens a menu from one of its controls: tells the browser where the control
 * is, in this page or the top bar. A control no longer shown opens nothing.
 */
export function onPluginMenu(message: UiPluginMenu) {
  const selector = `[data-instance="${CSS.escape(message.instanceKey)}"] [data-key="${CSS.escape(message.anchor)}"]`;
  for (const [doc, topBar] of [
    [document, false],
    [topBarDoc(), true],
  ] as const) {
    const el = doc?.querySelector(selector);
    if (el) {
      send({ cmd: "open_plugin_menu", token: message.token, anchor: rect(el), top_bar: topBar });
      return;
    }
  }
}
