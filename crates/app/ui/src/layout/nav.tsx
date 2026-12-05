// Home and the history, back, forward and reload or stop, in the top bar: home and the
// history at its left; the others
// beside it, or at the start of the address field when the address bar is in the top
// bar (as in other browsers, where they lead into the address).

import { Show } from "solid-js";
import { send } from "../app/bridge";
import { BackIcon, CloseIcon, ForwardIcon, HomeIcon, ReloadIcon, RestoreIcon } from "../components/icons";
import { perform } from "../overlays/menu/actions";
import { ui } from "../app/store";

/** Home and the history sheet (`home`), and back, forward and reload (`history`), as asked. */
export function Nav(props: { home?: boolean; history?: boolean }) {
  return (
    <nav class="nav" classList={{ history: !props.home }}>
      <Show when={props.home}>
        <button class="icon" title="Home" aria-label="Home" onClick={() => send({ cmd: "home" })}>
          <HomeIcon />
        </button>
        {/* The sheet is the sidebar's; it opens there as the menu entry and Ctrl+H open it. */}
        <button class="icon" title="History (Ctrl+H)" aria-label="History" onClick={() => perform("history.show", null, null)}>
          <RestoreIcon />
        </button>
      </Show>
      <Show when={props.history}>
        <HistoryButtons />
      </Show>
    </nav>
  );
}

/** Back, forward and reload or stop. */
function HistoryButtons() {
  return (
    <>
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
    </>
  );
}
