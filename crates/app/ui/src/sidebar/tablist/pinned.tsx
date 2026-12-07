// Pinned tabs: favicon tiles in a grid above the tab list.

import { For, Show } from "solid-js";
import type { UiTab } from "../../bindings/UiTab";
import { shownAddress } from "../../app/address";
import { send } from "../../app/bridge";
import { draggable, target } from "../../app/interact";
import { ui } from "../../app/store";
import { acceptsTabs, pinnedTabs, selected, tabById, tabPointer, tabSource, unpinnedIn, unpinnedTabs, viewedWorkspace } from "./state";
import { TabIcon } from "./tabicon";

/** A pinned tab: a favicon tile in the grid above the tab list. */
function PinnedTile(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active || props.tab.id === ui.split;
  const label = () => props.tab.title || shownAddress(props.tab.url, false) || "New tab";
  const pointer = tabPointer(props.tab.id);
  return (
    <button
      ref={(el) => {
        draggable(el, tabSource(props.tab.id));
        target(el, {
          accepts: acceptsTabs,
          drop: (p, x) => {
            if (p.kind !== "tab") return;
            const r = el.getBoundingClientRect();
            const pinned = pinnedTabs();
            const after = (i: number) => pinned[i + 1]?.id ?? unpinnedTabs()[0]?.id ?? null;
            const index = pinned.findIndex((t) => t.id === props.tab.id);
            let before = x > r.left + r.width / 2 ? after(index) : props.tab.id;
            while (before !== null && p.ids.includes(before)) before = after(pinned.findIndex((t) => t.id === before));
            for (const id of p.ids) {
              if (!tabById(id)?.pinned) send({ cmd: "set_pinned", id, pinned: true });
              send({ cmd: "move_tab", id, before, workspace: viewedWorkspace(), group: null });
            }
          },
        });
      }}
      draggable="true"
      class="tile"
      classList={{
        active: active(),
        sleeping: props.tab.sleeping,
        selected: selected().includes(props.tab.id),
        waiting: props.tab.waiting && !active(),
      }}
      data-id={props.tab.id}
      role="tab"
      aria-selected={props.tab.id === ui.active}
      aria-label={label()}
      title={`${label()}${props.tab.from_program ? "\nOpened by another program" : ""}\nCtrl+click to select, Shift+click to select a range, right-click for more`}
      onPointerDown={pointer.onPointerDown}
      onClick={pointer.onClick}
      onMouseDown={pointer.onMouseDown}
    >
      <TabIcon tab={props.tab} />
    </button>
  );
}

/** Pinned tiles; dropping unpinned tabs on the grid pins them. */
export function PinnedGrid() {
  return (
    <Show when={pinnedTabs().length > 0}>
      <div
        ref={(el) =>
          target(el, {
            accepts: (p) => unpinnedIn(p).length > 0,
            drop: (p) => unpinnedIn(p).forEach((id) => send({ cmd: "set_pinned", id, pinned: true })),
          })
        }
        class="pinned-grid"
        role="tablist"
        aria-label="Pinned tabs"
      >
        <For each={pinnedTabs()}>{(tab) => <PinnedTile tab={tab} />}</For>
      </div>
    </Show>
  );
}
