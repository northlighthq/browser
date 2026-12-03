// The new tab row: above the tabs or right after the last one (Appearance settings).

import { Show } from "solid-js";
import { send } from "../../app/bridge";
import { BoxIcon, IncognitoIcon, PinIcon, PlusIcon } from "../../components/icons";
import { drag, target } from "../../app/interact";
import { onPerform } from "../../overlays/menu/actions";
import { unpinnedIn } from "./state";

/** Opens the container picker below `button`; the browser draws it like every menu. */
function openContainerPicker(button: HTMLElement) {
  const r = button.getBoundingClientRect();
  button.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: r.left, clientY: r.bottom + 2 }));
}

/**
 * Opens a new tab; the glasses beside it open a private one, and a right-click offers
 * both and a private group. While unpinned tabs are dragged it becomes the place to drop
 * them to pin them: same size and place, so nothing moves under the pointer when a drag
 * starts. By default it follows the last tab, so a short list reads as room for more
 * tabs; above the tabs it stays in one place, which is easier to find.
 */
export function NewTabRow() {
  // The shortcut for a container tab (Ctrl+Shift+E by default) shows the same picker.
  // Registered when the row is created, not when the module loads, so that it does not
  // depend on the order in which modules load (the menu's registry must exist first).
  onPerform("container.picker", () => {
    const button = document.querySelector<HTMLElement>(".new-tab-row .new-container");
    if (button) openContainerPicker(button);
    else console.error("cannot show the container picker: the new tab row is not shown");
  });
  const pinning = () => {
    const d = drag();
    return !!d && unpinnedIn(d.payload).length > 0;
  };
  return (
    <div class="new-tab-row">
      <button
        ref={(el) =>
          target(el, {
            accepts: (p) => unpinnedIn(p).length > 0,
            drop: (p) => unpinnedIn(p).forEach((id) => send({ cmd: "set_pinned", id, pinned: true })),
          })
        }
        class="row new-tab"
        classList={{ "pin-zone": pinning() }}
        title="New tab (Ctrl+T)\nRight-click for a private tab or group"
        aria-label="New tab"
        onClick={() => send({ cmd: "new_tab" })}
      >
        <Show when={pinning()} fallback={<PlusIcon />}>
          <PinIcon />
        </Show>
        <span class="title">{pinning() ? "Drop here to pin" : "New tab"}</span>
      </button>
      <Show when={!pinning()}>
        <button
          class="icon small new-container"
          title="New tab in a container (Ctrl+Shift+E)"
          aria-label="New tab in a container"
          aria-haspopup="menu"
          onClick={(e) => openContainerPicker(e.currentTarget)}
        >
          <BoxIcon />
        </button>
        <button
          class="icon small new-private"
          title="New private tab (Ctrl+Shift+N)"
          aria-label="New private tab"
          onClick={() => send({ cmd: "new_private_tab" })}
        >
          <IncognitoIcon />
        </button>
      </Show>
    </div>
  );
}
