// The upload menu, drawn on the surface next to the page's file input (state.ts).
//
// Keyboard: the menu takes the focus when it opens, on its first item. Up and Down (and
// Home, End) move between the items, a letter moves to the next item starting with it,
// Enter or Space picks one, Escape closes the menu and gives the page the keyboard back.
// "From a link…" opens a field in place: Enter fetches what was typed, and the field
// keeps its own keys. "From <storage>…" shows the storage's files in place of the items
// (remote.tsx), with keys of its own for folders.

import { createEffect, createSignal, For, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { UiLink } from "../../bindings/UiLink";
import { send } from "../../app/bridge";
import { FolderIcon, FolderOpenIcon, GlobeIcon, LinkIcon } from "../../components/icons";
import { current, placePanel, sizeReporter, visible } from "../../layout/surface";
import { fileIcon } from "../../sheets/downloads";
import { RemoteFiles } from "./remote";
import { act, byteSize as size, closing, menu, type Menu } from "./state";

/** The menu's items in order: the rows the arrow keys move between. */
const items = (el: HTMLElement) => [...el.querySelectorAll<HTMLElement>('[role="menuitem"]')];

/** The upload menu, drawn on the surface; mounted once in its document. */
export function UploadLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window & typeof globalThis;
  let el: HTMLDivElement | undefined;
  let observer: ResizeObserver | undefined;

  const report = sizeReporter((token, s) => send({ cmd: "layout_upload_menu", token, size: s }));
  const layout = () => {
    const m = untrack(menu);
    if (el && m && !untrack(closing)) report(el, m.token);
  };

  createEffect(() => {
    const use = current();
    const m = menu();
    if (el && use && m && use.token === m.token) placePanel(el, use);
  });

  // On screen: the first item takes the keyboard focus.
  createEffect(() => {
    const m = menu();
    if (visible() && m && current()?.token === m.token && el && !el.contains(doc.activeElement)) {
      items(el)[0]?.focus({ preventScroll: true });
    }
  });

  const cancel = (refocus: boolean) => {
    const m = untrack(menu);
    if (m && !untrack(closing)) act(m.token, { do: "cancel", refocus });
  };

  const onKey = (e: KeyboardEvent) => {
    const m = untrack(menu);
    if (!m || untrack(closing) || !el) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      cancel(true);
      return;
    }
    const target = e.target as HTMLElement | null;
    // The link field keeps its own keys.
    if (target?.getAttribute("role") !== "menuitem") return;
    const list = items(el);
    const at = list.indexOf(target);
    const go = (i: number) => {
      e.preventDefault();
      list[(i + list.length) % list.length]?.focus();
    };
    switch (e.key) {
      case "ArrowDown":
        return go(at + 1);
      case "ArrowUp":
        return go(at - 1);
      case "Home":
        return go(0);
      case "End":
        return go(list.length - 1);
    }
    if (e.key.length === 1 && e.key !== " " && !e.ctrlKey && !e.altKey && !e.metaKey) {
      // Type-ahead: the next item whose label starts with the key.
      const k = e.key.toLowerCase();
      for (let n = 1; n <= list.length; n++) {
        const i = (at + n) % list.length;
        if (list[i]?.textContent?.trim().toLowerCase().startsWith(k)) return go(i);
      }
    }
  };
  const onPointerDown = (e: PointerEvent) => {
    // A press on the surface around the menu.
    if (untrack(menu) && !(e.target as Element | null)?.closest?.(".upload-menu")) cancel(false);
  };
  // The focus left for another view: a press on the page or elsewhere in the window.
  const onBlur = () => cancel(false);
  doc.addEventListener("keydown", onKey, true);
  doc.addEventListener("pointerdown", onPointerDown, true);
  win.addEventListener("blur", onBlur);
  onCleanup(() => {
    doc.removeEventListener("keydown", onKey, true);
    doc.removeEventListener("pointerdown", onPointerDown, true);
    win.removeEventListener("blur", onBlur);
  });

  const Body = (p: { m: Menu }) => {
    const [linkOpen, setLinkOpen] = createSignal(false);
    let field: HTMLInputElement | undefined;
    onMount(() => {
      // Measured at once and whenever the contents change; created from the surface's
      // own window, as Chromium delivers observations in the observing realm's frames.
      queueMicrotask(layout);
      observer = new win.ResizeObserver(layout);
      if (el) observer.observe(el);
    });
    onCleanup(() => observer?.disconnect());
    createEffect(on(() => p.m.body, () => queueMicrotask(layout), { defer: true }));
    const link = (): UiLink => p.m.body.link;
    const fetching = () => link().state === "fetching";
    let bar: HTMLDivElement | undefined;
    createEffect(() => {
      const l = link();
      if (!bar || l.state !== "fetching") return;
      // CSSOM properties are allowed by the page's Content-Security-Policy.
      bar.style.setProperty("--done", l.total ? `${Math.min(100, (l.received / l.total) * 100)}%` : "0%");
    });
    const openLink = () => {
      setLinkOpen(true);
      queueMicrotask(() => field?.focus());
    };
    const submit = (e: Event) => {
      e.preventDefault();
      if (field && !fetching()) act(p.m.token, { do: "link", url: field.value });
    };
    const recent = () => p.m.body.recent ?? [];
    return (
      <div
        ref={el}
        class="menu upload-menu"
        classList={{ placed: current()?.token === p.m.token, closing: closing(), browsing: p.m.body.browse !== null }}
        role="menu"
        aria-label={p.m.body.multiple ? "Choose files for the page" : "Choose a file for the page"}
      >
        <Show when={p.m.body.remote && p.m.body.browse}>
          {(browse) => <RemoteFiles token={p.m.token} storage={p.m.body.remote!} browse={browse()} accepts={p.m.body.accept.length > 0} />}
        </Show>
        <Show when={p.m.body.browse === null}>
          <button class="menu-item" role="menuitem" tabindex="-1" data-upload="computer" onClick={() => act(p.m.token, { do: "computer" })}>
            <span class="menu-icon">
              <FolderOpenIcon />
            </span>
            <span class="menu-text">From your computer…</span>
          </button>
          <button
            class="menu-item"
            classList={{ open: linkOpen() }}
            role="menuitem"
            tabindex="-1"
            data-upload="link"
            aria-expanded={linkOpen()}
            onClick={() => (linkOpen() ? field?.focus() : openLink())}
          >
            <span class="menu-icon">
              <LinkIcon />
            </span>
            <span class="menu-text">From a link…</span>
          </button>
          <Show when={linkOpen()}>
            <form class="upload-link" onSubmit={submit}>
              <div class="upload-link-row">
                <input
                  ref={field}
                  class="upload-link-field"
                  type="url"
                  inputmode="url"
                  placeholder="https://"
                  aria-label="Link to a file"
                  autocomplete="off"
                  spellcheck={false}
                  disabled={fetching()}
                />
                <Show
                  when={fetching()}
                  fallback={
                    <button class="button primary" type="submit">
                      Get
                    </button>
                  }
                >
                  <button class="button" type="button" onClick={() => act(p.m.token, { do: "stop_link" })}>
                    Stop
                  </button>
                </Show>
              </div>
              <Switch>
                <Match when={link().state === "fetching" && (link() as Extract<UiLink, { state: "fetching" }>)}>
                  {(f) => (
                    <div class="upload-progress" role="status">
                      <div ref={bar} class="upload-bar" classList={{ unknown: f().total === null }} />
                      <span class="upload-note">
                        {f().origin.replace(/^https:\/\//, "")} · {size(f().received)}
                        {f().total !== null ? ` of ${size(f().total ?? 0)}` : ""}
                      </span>
                    </div>
                  )}
                </Match>
                <Match when={link().state === "failed" && (link() as Extract<UiLink, { state: "failed" }>)}>
                  {(f) => (
                    <p class="upload-error" role="alert">
                      {f().error}
                    </p>
                  )}
                </Match>
              </Switch>
            </form>
          </Show>
          <Show when={p.m.body.remote}>
            {(remote) => (
              <button class="menu-item" role="menuitem" tabindex="-1" data-upload="remote" onClick={() => act(p.m.token, { do: "remote" })}>
                <span class="menu-icon">{remote().web ? <GlobeIcon /> : <FolderIcon />}</span>
                <span class="menu-text">From {remote().name}…</span>
              </button>
            )}
          </Show>
          <Show when={recent().length > 0}>
            <div class="menu-separator" role="separator" />
            <div class="upload-heading" id="upload-recent">
              {p.m.body.private ? "Downloaded in this private tab" : "Your last downloads"}
            </div>
            <div role="group" aria-labelledby="upload-recent">
              <For each={recent()}>
                {(name, row) => (
                  <button class="menu-item" role="menuitem" tabindex="-1" data-upload="recent" title={name} onClick={() => act(p.m.token, { do: "recent", row: row() })}>
                    <span class="menu-icon">{fileIcon(name)}</span>
                    <span class="menu-text">{name}</span>
                  </button>
                )}
              </For>
            </div>
          </Show>
        </Show>
        <Show when={p.m.body.accept.length > 0}>
          <p class="upload-accept">Accepts {p.m.body.accept.join(", ")}</p>
        </Show>
      </div>
    );
  };

  return (
    <div class="upload-layer">
      <Show when={menu()?.token} keyed>
        {(token) => <Show when={menu()?.token === token && menu()}>{(m) => <Body m={m()} />}</Show>}
      </Show>
    </div>
  );
}
