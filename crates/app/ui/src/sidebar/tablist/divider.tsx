// The line between the pinned tabs and the others, with "Clear", which closes the
// others; the browser's notice then offers to bring them back for a few seconds.

import { Show } from "solid-js";
import { send } from "../../app/bridge";
import { ui } from "../../app/store";
import { pinnedTabs, unpinnedTabs, viewedWorkspace } from "./state";

/**
 * Shown while clearing would close something worth closing: unpinned tabs beside pinned
 * ones, or more than one (a lone tab would only be replaced by a new one). A peeked
 * workspace is not cleared.
 */
export function TabsDivider() {
  const shown = () => {
    const unpinned = unpinnedTabs().length;
    return viewedWorkspace() === ui.activeWorkspace && (unpinned > 1 || (unpinned === 1 && pinnedTabs().length > 0));
  };
  return (
    <Show when={shown()}>
      <div class="tabs-divider">
        <span class="tabs-divider-line" aria-hidden="true" />
        <button class="tabs-clear" title="Close the tabs that are not pinned" onClick={() => send({ cmd: "clear_tabs" })}>
          Clear
        </button>
      </div>
    </Show>
  );
}
