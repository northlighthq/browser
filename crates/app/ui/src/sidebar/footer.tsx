// The sidebar's footer: the profile menu, the workspace switcher, the history and the
// downloads, each where the layout in use places it (`footer`, `workspaces`,
// `downloads`, which places the history button too).

import { createEffect, Show } from "solid-js";
import { DownloadIcon, RestoreIcon, UserIcon } from "../components/icons";
import type { SheetState } from "../sheets/sheet";
import { Switcher } from "./spaces";
import { placed, ui } from "../app/store";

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
  history: SheetState;
  showHistory: () => void;
  historyRef: (el: HTMLButtonElement) => void;
}) {
  const downloading = () => ui.downloads.some((d) => d.state === "running");
  // How far the running downloads are together, in percent; unknown sizes count as
  // a quarter done so the ring still shows that something runs.
  const downloadProgress = () => {
    const running = ui.downloads.filter((d) => d.state === "running");
    const known = running.filter((d) => d.total > 0);
    if (known.length === 0) return 25;
    const received = known.reduce((n, d) => n + d.received, 0);
    const total = known.reduce((n, d) => n + d.total, 0);
    return Math.round((received / total) * 100);
  };
  return (
    <Show when={placed("sidebar", "footer") || placed("sidebar", "workspaces") || placed("sidebar", "downloads")}>
      <footer class="footer">
        <Show when={placed("sidebar", "footer")}>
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
        </Show>
        <Show when={placed("sidebar", "workspaces")}>
          <Switcher manageOpen={props.spaces.open()} manageRef={props.spacesRef} onManage={() => (props.spaces.open() ? props.spaces.hide() : props.showSpaces())} />
        </Show>
        <Show when={placed("sidebar", "downloads")}>
          {/* History sits beside the downloads: both list what this session left behind. */}
          <button
            ref={props.historyRef}
            class="icon"
            classList={{ open: props.history.open() }}
            title="History"
            aria-label="History"
            aria-expanded={props.history.open()}
            onClick={() => (props.history.open() ? props.history.hide() : props.showHistory())}
          >
            <RestoreIcon />
          </button>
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
              <span
                class="download-ring"
                ref={(el) => createEffect(() => el.style.setProperty("--p", String(downloadProgress())))}
              />
            </Show>
          </button>
        </Show>
      </footer>
    </Show>
  );
}
