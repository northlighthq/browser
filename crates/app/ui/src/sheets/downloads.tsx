// The downloads sheet: the downloads of this session, newest first.

import { createEffect, createSignal, For, Match, Show, Switch, untrack, type JSX } from "solid-js";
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

declare global {
  // Called by the browser process (`lend_downloads` in shell/download_drag.rs) through
  // DevTools: returns the hidden input it then gives the files of downloads `ids`, in
  // that order. Web content never reaches this page.
  var lendTarget: (ids: number[]) => HTMLInputElement;
}

/**
 * The page's own copies of finished downloads, by download id: what a dragged row
 * carries. Chromium drags a file only when this page's renderer may read it, which
 * the browser allows when it gives the page the file (see shell/download_drag.rs).
 */
const lent = new Map<number, File>();
/** The downloads held in `lent`: their rows can be dragged. */
const [held, setHeld] = createSignal<ReadonlySet<number>>(new Set());
/** The ids the browser is giving the files of now, in its order. */
let lending: number[] = [];
let target: HTMLInputElement | undefined;

globalThis.lendTarget = (ids) => {
  if (!target) {
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    input.hidden = true;
    input.tabIndex = -1;
    input.addEventListener("change", () => {
      const files = [...(input.files ?? [])];
      const asked = lending;
      // In the order asked; a file whose name differs from its download's is not taken.
      asked.forEach((id, i) => {
        const file = files[i];
        const entry = ui.downloads.find((d) => d.id === id);
        if (file && entry && file.name === entry.name) lent.set(id, file);
      });
      lending = [];
      input.value = "";
      setHeld(new Set(lent.keys()));
      // Downloads that finished meanwhile; never again those just asked for.
      if (ui.downloads.some((d) => d.state === "done" && !lent.has(d.id) && !asked.includes(d.id))) lendMissing();
    });
    document.body.append(input);
    target = input;
  }
  lending = ids;
  return target;
};

/** Asks the browser for copies of the finished downloads this page does not hold yet. */
function lendMissing() {
  const done = ui.downloads.filter((d) => d.state === "done");
  for (const id of [...lent.keys()]) if (!done.some((d) => d.id === id)) lent.delete(id);
  if (untrack(held).size !== lent.size) setHeld(new Set(lent.keys()));
  if (done.some((d) => !lent.has(d.id))) send({ cmd: "lend_downloads", held: [...lent.keys()] });
}

/**
 * Starts a native drag of finished download `item` from row `el`: the file itself,
 * which a file manager copies and a page takes as a dropped file. Its image is the
 * file's symbol and name.
 */
function dragFile(e: DragEvent, item: DownloadEntry, el: HTMLElement) {
  const file = lent.get(item.id);
  const dt = e.dataTransfer;
  if (!file || !dt) {
    e.preventDefault();
    return;
  }
  dt.items.add(file);
  dt.effectAllowed = "copy";
  const image = document.createElement("div");
  image.className = "download-drag-image";
  const icon = el.querySelector(".download-icon")?.cloneNode(true);
  if (icon) image.append(icon);
  const name = document.createElement("span");
  name.textContent = item.name;
  image.append(name);
  document.body.append(image);
  dt.setDragImage(image, 16, 16);
  setTimeout(() => image.remove(), 0);
  el.classList.add("drag-source");
  el.addEventListener("dragend", () => el.classList.remove("drag-source"), { once: true });
}

/** The symbol of a file's type, from its name. */
export const fileIcon = (name: string) => (FILE_TYPES.find(([type]) => type.test(name.toLowerCase()))?.[1] ?? (() => <FileIcon />))();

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
    <div
      class="download"
      classList={{ canceled: props.item.state === "canceled" }}
      data-download={props.item.id}
      draggable={props.item.state === "done" && held().has(props.item.id) ? "true" : "false"}
      onDragStart={(e) => dragFile(e, props.item, e.currentTarget)}
    >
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
  // Copies of finished downloads are asked for while the sheet is mounted, so that a
  // row is ready to drag when the pointer reaches it: a drag starts synchronously.
  createEffect(lendMissing);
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
