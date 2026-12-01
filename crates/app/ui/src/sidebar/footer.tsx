// The sidebar's footer: the profile menu, the workspace switcher and the downloads.

import { Show } from "solid-js";
import { DownloadIcon, UserIcon } from "../icons";
import type { SheetState } from "../sheets/sheet";
import { Switcher } from "../spaces";
import { ui } from "../store";

/**
 * `downloads` and `spaces` are the sheets the footer's buttons open; `showSpaces` and
 * `showDownloads` open them (widening a compact sidebar first). The refs receive the
 * buttons, which do not count as clicks outside their sheets.
 */
export function Footer(props: {
  downloads: SheetState;
  spaces: SheetState;
  showSpaces: () => void;
  showDownloads: () => void;
  downloadsRef: (el: HTMLButtonElement) => void;
  spacesRef: (el: HTMLButtonElement) => void;
}) {
  const downloading = () => ui.downloads.some((d) => d.state === "running");
  return (
    <footer class="footer">
      <button
        class="icon profile"
        title="Profile, settings and theme"
        aria-label="Profile menu"
        aria-haspopup="menu"
        onClick={(e) => {
          // The browser draws this menu like every other one, over the whole window.
          const r = e.currentTarget.getBoundingClientRect();
          e.currentTarget.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: r.left + 4, clientY: r.top - 4 }));
        }}
      >
        <span class="avatar">
          <UserIcon />
        </span>
      </button>
      <Switcher manageOpen={props.spaces.open()} manageRef={props.spacesRef} onManage={() => (props.spaces.open() ? props.spaces.hide() : props.showSpaces())} />
      <button
        ref={props.downloadsRef}
        class="icon"
        classList={{ open: props.downloads.open() }}
        title="Downloads"
        aria-label="Downloads"
        aria-expanded={props.downloads.open()}
        onClick={() => (props.downloads.open() ? props.downloads.hide() : props.showDownloads())}
      >
        <DownloadIcon />
        <Show when={downloading()}>
          <span class="badge" />
        </Show>
      </button>
    </footer>
  );
}
