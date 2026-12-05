// The downloads sheet: the downloads of this session, newest first.

import { createEffect, createSignal, For, Match, Show, Switch, type JSX } from "solid-js";
import { formatBytes } from "../app/address";
import type { DownloadEntry } from "../bindings/DownloadEntry";
import { send } from "../app/bridge";
import {
  AppWindowIcon,
  CloseIcon,
  DiscIcon,
  FileAudioIcon,
  FileIcon,
  FileImageIcon,
  FilePdfIcon,
  FileTextIcon,
  FileVideoIcon,
  FileZipIcon,
  FolderIcon,
  OpenIcon,
  PauseIcon,
  PlayIcon,
  TrashIcon,
} from "../components/icons";
import { ui } from "../app/store";
import { Sheet, type SheetState } from "./sheet";

/** File types by extension, each with its symbol; anything else is a plain file. */
const FILE_TYPES: [RegExp, () => JSX.Element][] = [
  [/\.(zip|rar|7z|tar|gz|tgz|bz2|xz|zst)$/, () => <FileZipIcon size={20} />],
  [/\.(exe|msi|appimage|deb|rpm|apk|dmg|pkg|flatpak|run|sh|bat)$/, () => <AppWindowIcon size={20} />],
  [/\.(iso|img)$/, () => <DiscIcon size={20} />],
  [/\.(png|jpe?g|gif|webp|avif|svg|bmp|heic|ico)$/, () => <FileImageIcon size={20} />],
  [/\.(mp4|mkv|webm|mov|avi|m4v)$/, () => <FileVideoIcon size={20} />],
  [/\.(mp3|flac|ogg|opus|wav|m4a|aac)$/, () => <FileAudioIcon size={20} />],
  [/\.pdf$/, () => <FilePdfIcon size={20} />],
  [/\.(txt|md|csv|json|xml|log|docx?|odt|rtf|xlsx?|ods|pptx?|odp)$/, () => <FileTextIcon size={20} />],
];

/** The symbol of a file's type, from its name. */
const fileIcon = (name: string) => (FILE_TYPES.find(([type]) => type.test(name.toLowerCase()))?.[1] ?? (() => <FileIcon />))();

function Download(props: { item: DownloadEntry }) {
  const [confirming, setConfirming] = createSignal(false);
  // Paused by the user or interrupted: either way it waits to be resumed.
  const stopped = () => props.item.paused || props.item.interrupted;
  const percent = () => (props.item.total > 0 ? Math.round((props.item.received / props.item.total) * 100) : null);
  const size = () =>
    props.item.total > 0
      ? `${formatBytes(props.item.received)} of ${formatBytes(props.item.total)}`
      : formatBytes(props.item.received);
  return (
    <div class="download" classList={{ canceled: props.item.state === "canceled" }} data-download={props.item.id}>
      <span class="download-icon">{fileIcon(props.item.name)}</span>
      <div class="download-body">
        <span class="name" title={props.item.name}>
          {props.item.name}
        </span>
        <Switch>
          <Match when={props.item.state === "running"}>
            <div
              class="download-bar"
              classList={{ unknown: percent() === null, stopped: stopped() }}
              ref={(el) => createEffect(() => el.style.setProperty("--p", `${percent() ?? 30}%`))}
            >
              <span />
            </div>
            <span class="meta">
              {props.item.interrupted ? "Interrupted · " : props.item.paused ? "Paused · " : ""}
              {percent() !== null ? `${percent()}% · ` : ""}
              {size()}
            </span>
          </Match>
          <Match when={props.item.state === "done"}>
            <span class="meta">Done · {formatBytes(props.item.received)}</span>
          </Match>
          <Match when={props.item.state === "canceled"}>
            <span class="meta">Canceled</span>
          </Match>
        </Switch>
        <Show when={props.item.warning}>{(warning) => <span class="download-warning">{warning()}</span>}</Show>
      </div>
      <div class="download-actions">
        <Show when={props.item.state === "running"}>
          <button
            class="icon small"
            title={stopped() ? "Resume download" : "Pause download"}
            aria-label={`${stopped() ? "Resume" : "Pause"} downloading ${props.item.name}`}
            onClick={() => send({ cmd: "pause_download", id: props.item.id, pause: !stopped() })}
          >
            <Show when={stopped()} fallback={<PauseIcon />}>
              <PlayIcon />
            </Show>
          </button>
          <button
            class="icon small"
            title="Cancel download"
            aria-label={`Cancel downloading ${props.item.name}`}
            onClick={() => send({ cmd: "cancel_download", id: props.item.id })}
          >
            <CloseIcon size={12} />
          </button>
        </Show>
        <Show when={props.item.state === "done"}>
          <button
            class="icon small"
            title="Open in a new tab"
            aria-label={`Open ${props.item.name} in a new tab`}
            onClick={() => send({ cmd: "open_download", id: props.item.id })}
          >
            <OpenIcon />
          </button>
        </Show>
        <Show when={props.item.state !== "running"}>
          <button
            class="icon small delete"
            classList={{ confirm: confirming() }}
            title={props.item.state === "done" ? (confirming() ? "Click again to delete the file" : "Delete the file") : "Remove from the list"}
            aria-label={props.item.state === "done" ? `Delete ${props.item.name}` : `Remove ${props.item.name} from the list`}
            onClick={() => {
              // A finished download's file is deleted, so it asks once more first.
              if (props.item.state === "done" && !confirming()) return setConfirming(true);
              send({ cmd: "delete_download", id: props.item.id });
            }}
            onBlur={() => setConfirming(false)}
          >
            <Show when={confirming()} fallback={<TrashIcon />}>
              Delete?
            </Show>
          </button>
        </Show>
      </div>
    </div>
  );
}

export function DownloadsSheet(props: { sheet: SheetState; ref: (el: HTMLElement) => void }) {
  return (
    <Sheet
      sheet={props.sheet}
      class="downloads"
      title="Downloads"
      closeLabel="Close downloads"
      ref={props.ref}
      actions={
        <button class="icon small" title="Open downloads folder" aria-label="Open downloads folder" onClick={() => send({ cmd: "show_downloads" })}>
          <FolderIcon />
        </button>
      }
    >
      <div class="sheet-list">
        <For each={[...ui.downloads].reverse()} fallback={<div class="empty">No downloads yet</div>}>
          {(item) => <Download item={item} />}
        </For>
      </div>
    </Sheet>
  );
}
