// The new tab row: above the tabs or right after the last one (Appearance settings).

import { createEffect, createMemo, createSignal, on, onCleanup, Show } from "solid-js";
import { send } from "../../app/bridge";
import { BoxIcon, IncognitoIcon, PinIcon, PlusIcon } from "../../components/icons";
import { drag, target } from "../../app/interact";
import { onPerform } from "../../overlays/menu/actions";
import { acceptsRows, dropInList, setSlot, slotFromY, unpinnedIn } from "./state";

/** How long after a drag starts the pin zone may arm: the dragged row folds away in
 * 170 ms (styles/drag.css), and the rows below it, this one included, rise meanwhile. */
const ARM_AFTER_MS = 200;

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
  // A memo, so it changes only when a pinning drag starts or ends: the drag itself
  // changes on every target the pointer crosses, this zone included, which must not
  // disarm it.
  const pinning = createMemo(() => {
    const d = drag();
    return !!d && unpinnedIn(d.payload).length > 0;
  });
  // The zone takes only a drop the pointer brought to it. Dragging the last tab, or one
  // just above it, folds its row away and this row rises under the pointer: a tab let
  // go where it was grabbed must stay a tab, not be pinned. The zone arms once the
  // pointer has been outside it after the rows settled.
  let zone: HTMLElement | undefined;
  let since = 0;
  const [armed, setArmed] = createSignal(false);
  createEffect(
    on(pinning, () => {
      setArmed(false);
      since = performance.now();
    }),
  );
  const arm = (e: DragEvent) => {
    if (!pinning() || armed() || !zone) return;
    if (performance.now() - since >= ARM_AFTER_MS && !zone.contains(e.target as Node)) setArmed(true);
  };
  document.addEventListener("dragover", arm);
  onCleanup(() => document.removeEventListener("dragover", arm));
  return (
    <div class="new-tab-row">
      <button
        ref={(el) => {
          zone = el;
          // Until the zone arms, a drop here is a drop in the list: the row rose under
          // a pointer that meant the place below the last tab.
          target(el, {
            accepts: (p) => (armed() ? unpinnedIn(p).length > 0 : acceptsRows(p)),
            over: (p, _x, y) => {
              if (!armed()) setSlot(slotFromY(y, p));
            },
            drop: (p, _x, y) => {
              if (armed()) unpinnedIn(p).forEach((id) => send({ cmd: "set_pinned", id, pinned: true }));
              else dropInList(p, y);
            },
          });
        }}
        class="row new-tab"
        classList={{ "pin-zone": pinning(), armed: armed() }}
        title={pinning() ? "Drop here to pin" : "New tab (Ctrl+T)\nRight-click for a private tab or group"}
        aria-label={pinning() ? "Drop here to pin" : "New tab"}
        onClick={() => send({ cmd: "new_tab" })}
      >
        <Show when={pinning()} fallback={<PlusIcon />}>
          <PinIcon />
        </Show>
        {/* While pinning, only the pin: the dragged tab's image, which the system draws
            translucent, often lies right over this row and its title would show through
            any text here. */}
        <Show when={!pinning()}>
          <span class="title">New tab</span>
        </Show>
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
