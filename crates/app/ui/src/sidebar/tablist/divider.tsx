// The line between the pinned tabs and the others, with "Clear", which closes the
// others; the browser's notice then offers to bring them back for a few seconds.

import { Show } from "solid-js";
import { send } from "../../app/bridge";
import { ui } from "../../app/store";
import { pinnedTabs, unpinnedTabs, viewedWorkspace } from "./state";

/**
 * Always shown in the active workspace, so "Clear" keeps its place; it closes nothing
 * while there is no unpinned tab. A peeked workspace is not cleared.
 */
export function TabsDivider() {
  const shown = () => viewedWorkspace() === ui.activeWorkspace;
  return (
    <Show when={shown()}>
      <div class="tabs-divider" classList={{ alone: pinnedTabs().length === 0 }}>
        <span class="tabs-divider-line" aria-hidden="true" />
        <button class="tabs-clear" title="Close the tabs that are not pinned" disabled={unpinnedTabs().length === 0} onClick={() => send({ cmd: "clear_tabs" })}>
          Clear
        </button>
      </div>
    </Show>
  );
}
