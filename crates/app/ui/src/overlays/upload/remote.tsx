// "From <storage>…" in the upload menu (shell/upload_remote.rs): the user's files on
// the sync connection's storage, browsed in place of the menu's items. The browser keeps
// the folder shown and its rows; this page names a row by its place in the list, never
// a path, and only draws what the browser sent.
//
// Keyboard: Up and Down move between the rows (the menu's own keys), Enter or Space
// opens a folder or takes a file, Right opens a folder, Left or Backspace goes up a
// folder (at the top, back to the menu's items), Escape closes the menu. A folder
// opened takes the focus on its first row; going up puts it back on the folder left.

import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import type { UiRemoteBrowse } from "../../bindings/UiRemoteBrowse";
import type { UiRemoteStorage } from "../../bindings/UiRemoteStorage";
import { BackIcon, ChevronRightIcon, FolderIcon } from "../../components/icons";
import { fileIcon } from "../../sheets/downloads";
import { act, byteSize } from "./state";

export function RemoteFiles(props: { token: number; storage: UiRemoteStorage; browse: UiRemoteBrowse; accepts: boolean }) {
  let list: HTMLDivElement | undefined;
  let bar: HTMLDivElement | undefined;
  const key = () => props.browse.path.join("\u0000");
  const depth = () => props.browse.path.length;
  /** The way the last move went, for the list's slide: deeper or back up. */
  const [direction, setDirection] = createSignal<"down" | "up">("down");
  /** The folder just left by going up: it takes the focus when its parent is listed. */
  let left: string | null = null;
  createEffect(
    on(depth, (now, before) => {
      if (before === undefined) return;
      setDirection(now < before ? "up" : "down");
    }),
  );

  const up = () => {
    const path = props.browse.path;
    if (props.browse.fetching) return act(props.token, { do: "stop_remote" });
    if (path.length === 0) return act(props.token, { do: "remote_close" });
    left = path[path.length - 1] ?? null;
    list?.focus({ preventScroll: true });
    act(props.token, { do: "remote_up", depth: path.length - 1 });
  };
  const toDepth = (n: number) => {
    if (n === depth()) return;
    left = props.browse.path[n] ?? null;
    list?.focus({ preventScroll: true });
    act(props.token, { do: "remote_up", depth: n });
  };
  const open = (row: number) => {
    const entry = props.browse.rows?.[row];
    if (!entry || props.browse.fetching) return;
    // The list is replaced while the folder is listed: the focus waits on it.
    if (entry.directory) list?.focus({ preventScroll: true });
    act(props.token, { do: "remote_row", row });
  };

  // A folder listed: the focus goes to the folder left, or to the first row.
  createEffect(
    on(
      () => props.browse.rows,
      (rows) => {
        if (!rows || !list) return;
        queueMicrotask(() => {
          const items = [...(list?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [])];
          const target = left;
          left = null;
          const at = target === null ? 0 : Math.max(0, rows.findIndex((r) => r.directory && r.name === target));
          const active = list?.ownerDocument.activeElement ?? null;
          if (items.length && (target !== null || active === list || !list?.contains(active))) {
            items[at]?.focus({ preventScroll: false });
          }
        });
      },
    ),
  );

  createEffect(() => {
    const f = props.browse.fetching;
    if (!bar || !f) return;
    // CSSOM properties are allowed by the page's Content-Security-Policy.
    bar.style.setProperty("--done", f.total ? `${Math.min(100, (f.received / f.total) * 100)}%` : "0%");
  });

  const onKey = (e: KeyboardEvent) => {
    const target = e.target as HTMLElement | null;
    if (e.key === "ArrowLeft" || (e.key === "Backspace" && target?.tagName !== "INPUT")) {
      e.preventDefault();
      up();
      return;
    }
    if (e.key === "ArrowRight" && target?.dataset.row !== undefined) {
      const row = Number(target.dataset.row);
      if (props.browse.rows?.[row]?.directory) {
        e.preventDefault();
        open(row);
      }
    }
  };

  const empty = createMemo(() => props.browse.rows !== null && props.browse.rows.length === 0 && props.browse.error === null);

  return (
    <div class="upload-remote" onKeyDown={onKey}>
      <div class="upload-remote-bar">
        <button
          class="upload-remote-back"
          type="button"
          tabindex="-1"
          aria-label={depth() === 0 ? "Back to the menu" : "Up one folder"}
          title={depth() === 0 ? "Back" : "Up one folder"}
          onClick={up}
        >
          <BackIcon />
        </button>
        <nav class="upload-crumbs" aria-label="Folder">
          <button class="upload-crumb" classList={{ here: depth() === 0 }} type="button" tabindex="-1" onClick={() => toDepth(0)}>
            {props.storage.name}
          </button>
          <For each={props.browse.path}>
            {(name, i) => (
              <>
                <span class="upload-crumb-sep" aria-hidden="true">
                  <ChevronRightIcon />
                </span>
                <button
                  class="upload-crumb"
                  classList={{ here: i() === depth() - 1 }}
                  type="button"
                  tabindex="-1"
                  title={name}
                  aria-current={i() === depth() - 1 ? "location" : undefined}
                  onClick={() => toDepth(i() + 1)}
                >
                  {name}
                </button>
              </>
            )}
          </For>
        </nav>
      </div>
      <Show when={key()} keyed fallback={<Rows />}>
        {(_) => <Rows />}
      </Show>
      <Show when={props.browse.fetching}>
        {(f) => (
          <div class="upload-progress upload-remote-progress" role="status">
            <div ref={bar} class="upload-bar" classList={{ unknown: f().total === null }} />
            <div class="upload-remote-progress-row">
              <span class="upload-note">
                {f().name} · {byteSize(f().received)}
                {f().total !== null ? ` of ${byteSize(f().total ?? 0)}` : ""}
              </span>
              <button class="button" type="button" onClick={() => act(props.token, { do: "stop_remote" })}>
                Stop
              </button>
            </div>
          </div>
        )}
      </Show>
      <Show when={props.browse.error}>
        {(error) => (
          <p class="upload-error upload-remote-error" role="alert">
            {error()}
          </p>
        )}
      </Show>
    </div>
  );

  function Rows() {
    return (
      <div
        ref={(e) => {
          list = e;
          // A new folder's list holds the keyboard until its rows arrive.
          queueMicrotask(() => {
            if (!e.contains(e.ownerDocument.activeElement)) e.focus({ preventScroll: true });
          });
        }}
        class="upload-remote-list"
        classList={{ up: direction() === "up", busy: props.browse.fetching !== null }}
        tabindex="-1"
        role="group"
        aria-label={props.browse.path[props.browse.path.length - 1] ?? props.storage.name}
        aria-busy={props.browse.rows === null}
      >
        <Show
          when={props.browse.rows}
          fallback={
            <div class="upload-remote-loading" aria-label="Listing the folder">
              <span />
              <span />
              <span />
            </div>
          }
        >
          {(rows) => (
            <For each={rows()}>
              {(row, i) => (
                <button
                  class="menu-item upload-remote-row"
                  classList={{ folder: row.directory }}
                  role="menuitem"
                  tabindex="-1"
                  data-upload="remote-row"
                  data-row={i()}
                  title={row.name}
                  aria-disabled={props.browse.fetching !== null}
                  onClick={() => open(i())}
                >
                  <span class="menu-icon">{row.directory ? <FolderIcon /> : fileIcon(row.name)}</span>
                  <span class="menu-text">{row.name}</span>
                  <Show when={row.directory} fallback={<span class="upload-remote-size">{row.size === null ? "" : byteSize(row.size)}</span>}>
                    <span class="upload-remote-go" aria-hidden="true">
                      <ChevronRightIcon />
                    </span>
                  </Show>
                </button>
              )}
            </For>
          )}
        </Show>
        <Show when={empty()}>
          <p class="upload-remote-empty">{props.accepts ? "Nothing here the page accepts" : "This folder is empty"}</p>
        </Show>
        <Show when={props.browse.more > 0}>
          <p class="upload-remote-empty">{props.browse.more} more not listed</p>
        </Show>
      </div>
    );
  }
}
