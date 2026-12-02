// What the top bar shows (topbar.tsx opens its window): the window's title bar across
// its whole width.

import { createEffect, Show } from "solid-js";
import { send } from "../app/bridge";
import { bodyClass } from "../app/childdoc";
import { CloseIcon, MaximizeIcon, MinimizeIcon } from "../components/icons";
import { Nav } from "./nav";
import { Omnibox } from "../omnibox/omnibox";
import { applyLook, placed, sidebarRight, ui } from "../app/store";
import { topBarShown } from "./topbar";
import { PluginSlot } from "../plugins/slot";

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
 * The top bar: the window's title bar across its whole width. The navigation buttons at
 * the left and the address field in the middle where the layout in use puts them, and
 * the window buttons at the right where the window has no frame of its own. Its empty
 * space moves the window (`app-region: drag` in styles/topbar.css).
 */
export function TopBar(props: { doc: Document }) {
  bodyClass(props.doc, "light", () => ui.light);
  createEffect(() => applyLook(props.doc));
  bodyClass(props.doc, "right", sidebarRight);
  // The bar's height and the sidebar's width, which the address field is centred
  // beside, as the arrangement has them; set through the CSSOM like the look.
  createEffect(() => {
    const style = props.doc.body.style;
    const arrangement = ui.arrangement;
    if (!arrangement) return;
    style.setProperty("--top-bar-height", `${arrangement.topBar.size}px`);
    style.setProperty("--sidebar-width", `${arrangement.sidebar.size}px`);
  });
  return (
    <div class="topbar-row">
      <Show when={placed("topBar", "nav_buttons")}>
        <Nav />
      </Show>
      <PluginSlot placement="titlebar.leading" />
      <div class="topbar-middle">
        <Show when={topBarShown() && !ui.settingsOpen}>
          <Omnibox bar />
        </Show>
      </div>
      <PluginSlot placement="titlebar.trailing" />
      <Show when={ui.windowButtons}>
        <WindowButtons />
      </Show>
    </div>
  );
}
