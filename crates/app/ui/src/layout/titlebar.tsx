// What the top bar shows (topbar.tsx opens its window): the window's title bar across
// its whole width.

import { createEffect, Show } from "solid-js";
import { send } from "../app/bridge";
import { bodyClass } from "../app/childdoc";
import { CloseIcon, MaximizeIcon, MinimizeIcon } from "../components/icons";
import { Nav } from "./nav";
import { Omnibox } from "../omnibox/omnibox";
import { applyLook, ui } from "../app/store";
import { topBarShown } from "./topbar";

/** Minimize, maximize and close, where the window has no frame of its own. */
function WindowButtons() {
  return (
    <div class="window-buttons">
      <button class="window-button" title="Minimize" aria-label="Minimize" onClick={() => send({ cmd: "minimize_window" })}>
        <MinimizeIcon />
      </button>
      <button class="window-button" title="Maximize or restore" aria-label="Maximize or restore" onClick={() => send({ cmd: "toggle_maximize_window" })}>
        <MaximizeIcon />
      </button>
      <button class="window-button close" title="Close" aria-label="Close" onClick={() => send({ cmd: "close_window" })}>
        <CloseIcon size={14} />
      </button>
    </div>
  );
}

/**
 * The top bar: the window's title bar across its whole width. Home at the left; back,
 * forward and reload beside it, or, when the settings put the address field here, at
 * the start of the page area, leading into the long address field; the window buttons
 * at the right where the window has no frame of its own. Its empty space moves the
 * window (`app-region: drag` in styles/topbar.css).
 */
export function TopBar(props: { doc: Document }) {
  bodyClass(props.doc, "light", () => ui.light);
  createEffect(() => applyLook(props.doc));
  bodyClass(props.doc, "right", () => ui.settings.sidebarSide === "right");
  bodyClass(props.doc, "sidebar-compact", () => ui.compact);
  bodyClass(props.doc, "window-buttons", () => ui.windowButtons);
  return (
    <div class="topbar-row">
      <Nav home history={!topBarShown()} />
      <div class="topbar-middle">
        <Show when={topBarShown()}>
          <Nav history />
          <Show when={!ui.settingsOpen}>
            <Omnibox bar />
          </Show>
        </Show>
      </div>
      <Show when={ui.windowButtons}>
        <WindowButtons />
      </Show>
    </div>
  );
}
