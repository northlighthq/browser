import { createEffect, createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import { addressKind, formatBytes, shownAddress } from "./address";
import type { DownloadEntry } from "./bindings/DownloadEntry";
import type { UiState } from "./bindings/UiState";
import type { UiTab } from "./bindings/UiTab";
import { send, subscribe } from "./bridge";
import { DRAG_THRESHOLD, drag, dropTarget, type Group, groupEnd, groupOf, isNoop, setDrag } from "./drag";
import {
  BackIcon,
  CloseIcon,
  DownloadIcon,
  ForwardIcon,
  HomeIcon,
  InsecureIcon,
  LockIcon,
  PinIcon,
  PlusIcon,
  ReloadIcon,
  SearchIcon,
} from "./icons";
import "./styles.css";

declare global {
  // The latest state, read by the end-to-end tests through DevTools. The UI page is
  // never reachable from web content.
  var state: UiState;
}

/** Favicons arrive as PNGs re-encoded by the browser process; nothing else is shown. */
const FAVICON_PREFIX = "data:image/png;base64,";

const [ui, setUi] = createStore<UiState>({
  type: "state",
  tabs: [],
  active: null,
  url: "",
  loading: false,
  canGoBack: false,
  canGoForward: false,
  downloads: [],
});

function TabIcon(props: { tab: UiTab }) {
  const favicon = () => props.tab.favicon;
  return (
    <Switch fallback={<span class="favicon blank" />}>
      <Match when={props.tab.loading}>
        <span class="spinner" role="img" aria-label="Loading" />
      </Match>
      <Match when={favicon()?.startsWith(FAVICON_PREFIX) && favicon()}>
        {(src) => <img class="favicon" alt="" src={src()} />}
      </Match>
    </Switch>
  );
}

function Tab(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active;
  const host = () => shownAddress(props.tab.url, false);
  const label = () => props.tab.title || host() || "New tab";
  const dragging = () => drag()?.moving === true && drag()?.id === props.tab.id;
  const dropBefore = () => {
    const d = drag();
    return !!d?.moving && d.id !== props.tab.id && d.group === groupOf(props.tab) && d.before === props.tab.id;
  };

  const onPointerMove = (e: PointerEvent) => {
    const d = drag();
    if (!d || d.id !== props.tab.id) return;
    if (!d.moving && Math.abs(e.clientY - d.startY) < DRAG_THRESHOLD) return;
    const row = document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>(".tab");
    const over = row && ui.tabs.find((t) => t.id === Number(row.dataset.id));
    let before: number | null | undefined;
    if (over && groupOf(over) === d.group && row) {
      const rect = row.getBoundingClientRect();
      before = dropTarget(ui.tabs, over, e.clientY > rect.top + rect.height / 2);
    }
    setDrag({ ...d, moving: true, before });
  };

  const onPointerUp = () => {
    const d = drag();
    setDrag(null);
    if (!d?.moving || d.before === undefined || isNoop(ui.tabs, d.id, d.before)) return;
    send({ cmd: "move_tab", id: d.id, before: d.before });
  };

  return (
    <div
      class="row tab"
      classList={{
        active: active(),
        sleeping: props.tab.sleeping,
        pinned: props.tab.pinned,
        dragging: dragging(),
        "drop-before": dropBefore(),
      }}
      data-id={props.tab.id}
      role="tab"
      aria-selected={active()}
      title={props.tab.title ? `${props.tab.title}\n${host()}` : host()}
      onMouseDown={(e) => {
        if (e.button === 1) send({ cmd: "close_tab", id: props.tab.id });
        else if (e.button === 0) send({ cmd: "activate", id: props.tab.id });
      }}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        setDrag({ id: props.tab.id, group: groupOf(props.tab), startY: e.clientY, moving: false, before: undefined });
      }}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={() => setDrag(null)}
    >
      <TabIcon tab={props.tab} />
      <span class="title">{label()}</span>
      <button
        class="icon small pin"
        title={props.tab.pinned ? "Unpin" : "Pin"}
        aria-label={props.tab.pinned ? "Unpin" : "Pin"}
        aria-pressed={props.tab.pinned}
        onMouseDown={(e) => e.stopPropagation()}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={() => send({ cmd: "set_pinned", id: props.tab.id, pinned: !props.tab.pinned })}
      >
        <PinIcon />
      </button>
      <button
        class="icon small"
        title="Close tab (Ctrl+W)"
        aria-label="Close tab"
        onMouseDown={(e) => e.stopPropagation()}
        onPointerDown={(e) => e.stopPropagation()}
        onClick={() => send({ cmd: "close_tab", id: props.tab.id })}
      >
        <CloseIcon size={12} />
      </button>
    </div>
  );
}

function Download(props: { item: DownloadEntry }) {
  const size = () =>
    props.item.total > 0
      ? `${formatBytes(props.item.received)} of ${formatBytes(props.item.total)}`
      : formatBytes(props.item.received);
  return (
    <div class="download">
      <span class="name" title={props.item.name}>
        {props.item.name}
      </span>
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

function Omnibox() {
  let address!: HTMLInputElement;
  // True while the user types: pushed state must not overwrite their input.
  const [editing, setEditing] = createSignal(false);
  const [focused, setFocused] = createSignal(false);

  createEffect(() => {
    const url = ui.url;
    if (!editing()) address.value = shownAddress(url, focused());
  });

  subscribe((message) => {
    if (message.type === "state") {
      globalThis.state = message;
      // Keyed by id: unchanged tabs keep their DOM nodes, changed fields update in place.
      setUi(reconcile(message, { key: "id" }));
    } else {
      setEditing(false);
      address.focus();
    }
  });

  return (
    <label class="omnibox" classList={{ loading: ui.loading }}>
      <Switch>
        <Match when={addressKind(ui.url, focused()) === "search"}>
          <SearchIcon />
        </Match>
        <Match when={addressKind(ui.url, focused()) === "secure"}>
          <LockIcon />
        </Match>
        <Match when={addressKind(ui.url, focused()) === "insecure"}>
          <InsecureIcon />
        </Match>
      </Switch>
      <input
        ref={address}
        type="text"
        spellcheck={false}
        autocomplete="off"
        placeholder="Search or type a URL"
        aria-label="Address and search bar"
        onFocus={() => {
          setFocused(true);
          address.value = shownAddress(ui.url, true);
          address.select();
        }}
        onInput={() => setEditing(true)}
        onBlur={() => {
          setEditing(false);
          setFocused(false);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            // Read the input before `setEditing` lets the effect show the current URL.
            send({ cmd: "navigate", input: address.value });
            setEditing(false);
          } else if (e.key === "Escape") {
            setEditing(false);
            address.select();
          }
        }}
      />
    </label>
  );
}

/** How long the downloads sheet's closing animation runs, in ms; matches styles.css. */
const PANEL_CLOSE_MS = 180;

/** Whether the tab being dragged would drop after the last tab of `group`. */
function dropAtEnd(group: Group): boolean {
  const d = drag();
  if (!d?.moving || d.group !== group || d.before === undefined) return false;
  return d.before === groupEnd(ui.tabs, group) && !ui.tabs.some((t) => t.id === d.before && groupOf(t) === group);
}

function Sidebar() {
  // `mounted` keeps the panel in the DOM while its closing animation runs.
  const [downloadsOpen, setDownloadsOpen] = createSignal(false);
  const [mounted, setMounted] = createSignal(false);
  let panel: HTMLElement | undefined;
  let downloadsButton!: HTMLButtonElement;
  const pinned = () => ui.tabs.filter((t) => t.pinned);
  const others = () => ui.tabs.filter((t) => !t.pinned);
  const downloading = () => ui.downloads.some((d) => d.state === "running");

  // One highlight for the active tab that slides between rows instead of each row
  // painting its own background. It is positioned through CSSOM properties, which the
  // page's Content-Security-Policy allows (inline style attributes are not).
  let list!: HTMLDivElement;
  let highlight!: HTMLSpanElement;
  const placeHighlight = () => {
    const row = list.querySelector<HTMLElement>(`.tab[data-id="${ui.active}"]`);
    highlight.classList.toggle("visible", !!row);
    if (!row) return;
    highlight.style.setProperty("--y", `${row.offsetTop}px`);
    highlight.style.setProperty("--h", `${row.offsetHeight}px`);
  };
  createEffect(() => {
    // Track what moves the active row: the active id and the tab order.
    void ui.active;
    void ui.tabs.map((t) => `${t.id}:${t.pinned}`).join();
    queueMicrotask(placeHighlight);
  });
  const resize = new ResizeObserver(placeHighlight);
  onMount(() => resize.observe(list));
  onCleanup(() => resize.disconnect());

  const openDownloads = () => {
    setMounted(true);
    setDownloadsOpen(true);
  };
  const closeDownloads = () => {
    if (!downloadsOpen()) return;
    setDownloadsOpen(false);
    setTimeout(() => {
      if (!downloadsOpen()) setMounted(false);
    }, PANEL_CLOSE_MS);
  };

  // Close on any click outside the panel. Clicks on the page never reach this document,
  // but they take focus from it, which `blur` reports.
  const onPointerDown = (e: PointerEvent) => {
    const target = e.target as Node;
    if (panel?.contains(target) || downloadsButton.contains(target)) return;
    closeDownloads();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") closeDownloads();
  };
  document.addEventListener("pointerdown", onPointerDown);
  document.addEventListener("keydown", onKeyDown);
  window.addEventListener("blur", closeDownloads);
  onCleanup(() => {
    document.removeEventListener("pointerdown", onPointerDown);
    document.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("blur", closeDownloads);
  });

  return (
    <>
      <nav class="nav">
        <button class="icon" title="Back (Alt+Left)" aria-label="Back" disabled={!ui.canGoBack} onClick={() => send({ cmd: "back" })}>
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
        <button class="icon" title="Home" aria-label="Home" onClick={() => send({ cmd: "home" })}>
          <HomeIcon />
        </button>
      </nav>
      <Omnibox />
      <div class="list" ref={list}>
        <span ref={highlight} class="highlight" aria-hidden="true" />
        <div class="group" classList={{ "drop-end": dropAtEnd("pinned") }} role="tablist" aria-label="Pinned tabs">
          <For each={pinned()}>{(tab) => <Tab tab={tab} />}</For>
        </div>
        <Show when={pinned().length > 0}>
          <div class="divider" />
        </Show>
        <button class="row new-tab" title="New tab (Ctrl+T)" onClick={() => send({ cmd: "new_tab" })}>
          <PlusIcon />
          New tab
        </button>
        <div class="group" classList={{ "drop-end": dropAtEnd("others") }} role="tablist" aria-label="Tabs">
          <For each={others()}>{(tab) => <Tab tab={tab} />}</For>
        </div>
      </div>
      <Show when={mounted()}>
        <section
          ref={panel}
          class="downloads"
          classList={{ closing: !downloadsOpen() }}
          aria-label="Downloads"
        >
          <header class="downloads-header">
            <span class="grabber" aria-hidden="true" />
            <span class="downloads-title">Downloads</span>
            <button class="icon small" title="Close" aria-label="Close downloads" onClick={closeDownloads}>
              <CloseIcon size={12} />
            </button>
          </header>
          <div class="downloads-list">
            <For each={[...ui.downloads].reverse()} fallback={<div class="empty">No downloads yet</div>}>
              {(item) => <Download item={item} />}
            </For>
          </div>
        </section>
      </Show>
      <footer class="footer">
        <button
          ref={downloadsButton}
          class="icon"
          classList={{ open: downloadsOpen() }}
          title="Downloads"
          aria-label="Downloads"
          aria-expanded={downloadsOpen()}
          onClick={() => (downloadsOpen() ? closeDownloads() : openDownloads())}
        >
          <DownloadIcon />
          <Show when={downloading()}>
            <span class="badge" />
          </Show>
        </button>
      </footer>
    </>
  );
}

render(() => <Sidebar />, document.body);
