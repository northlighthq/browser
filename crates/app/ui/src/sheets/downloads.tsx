// The downloads sheet: the downloads of this session, newest first.

import { For, Match, Show, Switch } from "solid-js";
import { formatBytes } from "../address";
import type { DownloadEntry } from "../bindings/DownloadEntry";
import { send } from "../bridge";
import { CloseIcon, FolderIcon } from "../icons";
import { ui } from "../store";
import { Sheet, type SheetState } from "./sheet";

function Download(props: { item: DownloadEntry }) {
  const size = () =>
    props.item.total > 0
      ? `${formatBytes(props.item.received)} of ${formatBytes(props.item.total)}`
      : formatBytes(props.item.received);
  return (
    <div class="download" data-download={props.item.id}>
      <div class="download-head">
        <span class="name" title={props.item.name}>
          {props.item.name}
        </span>
        <Show when={props.item.state === "running"}>
          <button
            class="icon small"
            title="Cancel download"
            aria-label={`Cancel downloading ${props.item.name}`}
            onClick={() => send({ cmd: "cancel_download", id: props.item.id })}
          >
            <CloseIcon size={12} />
          </button>
        </Show>
      </div>
      <Switch>
        <Match when={props.item.state === "running"}>
          <progress
            max={props.item.total > 0 ? props.item.total : undefined}
            value={props.item.total > 0 ? props.item.received : undefined}
          />
          <span class="meta">{size()}</span>
        </Match>
        <Match when={props.item.state === "done"}>
          <span class="meta">Done · {formatBytes(props.item.received)}</span>
        </Match>
        <Match when={props.item.state === "canceled"}>
          <span class="meta">Canceled</span>
        </Match>
      </Switch>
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
