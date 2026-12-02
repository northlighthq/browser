// Installed plugins as the browser last sent them (`plugin_install::ui`), and sending
// the Plugins category's commands. The browser decides everything: this page draws
// what it was sent and reports what the user did.

import { createSignal } from "solid-js";
import type { PluginAction } from "../bindings/PluginAction";
import type { UiPlugins } from "../bindings/UiPlugins";
import { ask } from "../app/bridge";

export const [plugins, setPlugins] = createSignal<UiPlugins | null>(null);
/** A command the browser could not take (a malformed one, never expected). */
const [failed, setFailed] = createSignal<string | null>(null);
/**
 * Why the last command was refused, shown where the user acted: the browser answers a
 * command before running it and pushes its refusal with the plugins.
 */
export const refusal = () => failed() ?? plugins()?.refusal ?? null;

export function onPlugins(message: UiPlugins) {
  setPlugins(message);
}

/** Sends `action`; the browser's next message carries its refusal, if any. */
export function runPlugin(action: PluginAction): Promise<void> {
  setFailed(null);
  return ask({ cmd: "plugins", action }).catch((e: Error) => {
    setFailed(e.message);
  });
}
