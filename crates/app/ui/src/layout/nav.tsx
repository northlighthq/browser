// Home, back, forward and reload or stop: at the left of the top bar.

import { Show } from "solid-js";
import { send } from "../app/bridge";
import { BackIcon, CloseIcon, ForwardIcon, HomeIcon, ReloadIcon } from "../components/icons";
import { ui } from "../app/store";

/** Home, back, forward and reload, at the left of the top bar. */
export function Nav() {
  return (
    <nav class="nav">
      <button class="icon" title="Home" aria-label="Home" onClick={() => send({ cmd: "home" })}>
        <HomeIcon />
      </button>
      <button class="icon back" title="Back (Alt+Left)" aria-label="Back" disabled={!ui.canGoBack} onClick={() => send({ cmd: "back" })}>
        <BackIcon />
      </button>
      <button class="icon" title="Forward (Alt+Right)" aria-label="Forward" disabled={!ui.canGoForward} onClick={() => send({ cmd: "forward" })}>
        <ForwardIcon />
      </button>
      <button
        class="icon"
        title={ui.loading ? "Stop" : "Reload (Ctrl+R)"}
        aria-label={ui.loading ? "Stop" : "Reload"}
        onClick={() => send({ cmd: ui.loading ? "stop" : "reload" })}
      >
        <Show when={ui.loading} fallback={<ReloadIcon />}>
          <CloseIcon size={13} />
        </Show>
      </button>
    </nav>
  );
}
