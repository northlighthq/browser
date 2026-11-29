import { createEffect, createSignal, For, type JSX, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import { addressKind, formatBytes, shownAddress } from "./address";
import type { DownloadEntry } from "./bindings/DownloadEntry";
import type { UiPrompt } from "./bindings/UiPrompt";
import type { UiState } from "./bindings/UiState";
import type { UiSuggestion } from "./bindings/UiSuggestion";
import type { UiTab } from "./bindings/UiTab";
import { send, subscribe } from "./bridge";
import { DRAG_THRESHOLD, drag, dropTarget, type Group, groupEnd, groupOf, isNoop, setDrag } from "./drag";
import {
  BackIcon,
  BookIcon,
  BriefcaseIcon,
  CodeIcon,
  HeartIcon,
  StarIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  DownloadIcon,
  FolderIcon,
  ForwardIcon,
  HomeIcon,
  InsecureIcon,
  LayersIcon,
  LockIcon,
  MutedIcon,
  PlusIcon,
  ReloadIcon,
  SearchIcon,
  MoonIcon,
  SidebarIcon,
  SpeakerIcon,
  SunIcon,
} from "./icons";
import "./styles.css";
import { ClockWidget, MediaWidget, SessionWidget } from "./widgets";

declare global {
  // The latest state, read by the end-to-end tests through DevTools. The UI page is
  // never reachable from web content.
  var state: UiState;
}

/** Favicons arrive as PNGs re-encoded by the browser process; nothing else is shown. */
const FAVICON_PREFIX = "data:image/png;base64,";

/** How long a sheet's closing animation runs, in ms; matches styles.css. */
const SHEET_CLOSE_MS = 180;

/** How long a closing tab collapses before it is closed, in ms; matches styles.css. */
const TAB_CLOSE_MS = 160;

// Tabs collapsing before they close. The browser closes them after the animation.
const [closing, setClosing] = createSignal<ReadonlySet<number>>(new Set());

function closeTab(id: number) {
  if (closing().has(id)) return;
  setClosing((s) => new Set(s).add(id));
  setTimeout(() => {
    send({ cmd: "close_tab", id });
    setClosing((s) => {
      const next = new Set(s);
      next.delete(id);
      return next;
    });
  }, TAB_CLOSE_MS);
}

const [ui, setUi] = createStore<UiState>({
  type: "state",
  tabs: [],
  active: null,
  url: "",
  loading: false,
  canGoBack: false,
  canGoForward: false,
  downloads: [],
  find: null,
  zoom: 100,
  status: "",
  compact: false,
  prompt: null,
  light: false,
  suggestions: [],
  workspaces: [],
  activeWorkspace: 1,
  split: null,
});

// Requests from the browser to focus a field; each bump re-runs the effect that focuses.
const [focusAddress, setFocusAddress] = createSignal(0);
const [findOpen, setFindOpen] = createSignal(false);
const [focusFind, setFocusFind] = createSignal(0);

subscribe((message) => {
  if (message.type === "state") {
    globalThis.state = message;
    // Keyed by id: unchanged tabs keep their DOM nodes, changed fields update in place.
    setUi(reconcile(message, { key: "id" }));
  } else if (message.type === "focus-find") {
    setFindOpen(true);
    setFocusFind((n) => n + 1);
  } else {
    setFocusAddress((n) => n + 1);
  }
});

/** A sheet that stays mounted while its closing animation runs. */
function createSheet() {
  const [open, setOpen] = createSignal(false);
  const [mounted, setMounted] = createSignal(false);
  return {
    open,
    mounted,
    show: () => {
      setMounted(true);
      setOpen(true);
    },
    hide: () => {
      if (!open()) return;
      setOpen(false);
      setTimeout(() => {
        if (!open()) setMounted(false);
      }, SHEET_CLOSE_MS);
    },
  };
}

/** The tab whose context menu is open, and where the pointer was. */
const [tabMenu, setTabMenu] = createSignal<{ id: number; x: number; y: number } | null>(null);

function openTabMenu(e: MouseEvent, id: number) {
  e.preventDefault();
  setTabMenu({ id, x: e.clientX, y: e.clientY });
}

/** Pin, split, mute and close for one tab, opened by right-clicking it. */
function TabMenu(props: { menu: { id: number; x: number; y: number } }) {
  let menu!: HTMLDivElement;
  const tab = () => ui.tabs.find((t) => t.id === props.menu.id);
  const run = (action: () => void) => {
    action();
    setTabMenu(null);
  };
  onMount(() => {
    // Keep the menu inside the sidebar; CSSOM properties are allowed by the CSP.
    const width = menu.offsetWidth;
    const height = menu.offsetHeight;
    menu.style.setProperty("--x", `${Math.min(props.menu.x, window.innerWidth - width - 6)}px`);
    menu.style.setProperty("--y", `${Math.min(props.menu.y, window.innerHeight - height - 6)}px`);
    menu.querySelector<HTMLButtonElement>("button")?.focus();
  });
  return (
    <Show when={tab()}>
      {(t) => (
        <div ref={menu} class="menu" role="menu" aria-label="Tab actions" onKeyDown={(e) => e.key === "Escape" && setTabMenu(null)}>
          <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "set_pinned", id: t().id, pinned: !t().pinned }))}>
            {t().pinned ? "Unpin tab" : "Pin tab"}
          </button>
          <Show when={t().id !== ui.active}>
            <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "split_with", id: t().id }))}>
              Open side by side
            </button>
          </Show>
          <Show when={t().audible || t().muted}>
            <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "set_muted", id: t().id, muted: !t().muted }))}>
              {t().muted ? "Unmute tab" : "Mute tab"}
            </button>
          </Show>
          <div class="menu-separator" />
          <button class="menu-item" role="menuitem" onClick={() => run(() => closeTab(t().id))}>
            Close tab
          </button>
        </div>
      )}
    </Show>
  );
}

/** A pinned tab: a favicon tile in the grid above the tab list. */
function PinnedTile(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active || props.tab.id === ui.split;
  const label = () => props.tab.title || shownAddress(props.tab.url, false) || "New tab";
  return (
    <button
      class="tile"
      classList={{ active: active(), sleeping: props.tab.sleeping, waiting: props.tab.waiting && !active() }}
      role="tab"
      aria-selected={props.tab.id === ui.active}
      aria-label={label()}
      title={`${label()}\nRight-click for more`}
      onMouseDown={(e) => {
        if (e.button === 1) closeTab(props.tab.id);
        else if (e.button === 0 && e.ctrlKey) send({ cmd: "split_with", id: props.tab.id });
        else if (e.button === 0) send({ cmd: "activate", id: props.tab.id, focus: true });
      }}
      onContextMenu={(e) => openTabMenu(e, props.tab.id)}
    >
      <TabIcon tab={props.tab} />
    </button>
  );
}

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
    if (d && !d.moving) send({ cmd: "activate", id: d.id, focus: true });
    if (!d?.moving || d.before === undefined || isNoop(ui.tabs, d.id, d.before)) return;
    send({ cmd: "move_tab", id: d.id, before: d.before });
  };

  const stop = (e: Event) => e.stopPropagation();

  return (
    <div
      class="row tab"
      classList={{
        active: active(),
        sleeping: props.tab.sleeping,
        pinned: props.tab.pinned,
        dragging: dragging(),
        "drop-before": dropBefore(),
        waiting: props.tab.waiting && !active(),
        closing: closing().has(props.tab.id),
        split: ui.split === props.tab.id,
      }}
      data-id={props.tab.id}
      role="tab"
      aria-selected={active()}
      title={`${props.tab.title ? `${props.tab.title}\n${host()}` : host()}\nRight-click for more`}
      onMouseDown={(e) => {
        if (e.button === 1) closeTab(props.tab.id);
        else if (e.button === 0 && e.ctrlKey) send({ cmd: "split_with", id: props.tab.id });
        // Shown at once; the focus moves to the page on release, as moving it now would
        // cancel a drag that starts with this press (see `Command::Activate`).
        else if (e.button === 0) send({ cmd: "activate", id: props.tab.id, focus: false });
      }}
      onPointerDown={(e) => {
        if (e.button !== 0 || e.ctrlKey) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        setDrag({ id: props.tab.id, group: groupOf(props.tab), startY: e.clientY, moving: false, before: undefined });
      }}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={() => setDrag(null)}
      onContextMenu={(e) => openTabMenu(e, props.tab.id)}
    >
      <TabIcon tab={props.tab} />
      <span class="title">{label()}</span>
      <Show when={props.tab.audible || props.tab.muted}>
        <button
          class="icon small audio"
          classList={{ muted: props.tab.muted }}
          title={props.tab.muted ? "Unmute tab" : "Mute tab"}
          aria-label={props.tab.muted ? "Unmute tab" : "Mute tab"}
          aria-pressed={props.tab.muted}
          onMouseDown={stop}
          onPointerDown={stop}
          onClick={() => send({ cmd: "set_muted", id: props.tab.id, muted: !props.tab.muted })}
        >
          <Show when={props.tab.muted} fallback={<SpeakerIcon />}>
            <MutedIcon />
          </Show>
        </button>
      </Show>
      <button
        class="icon small"
        title="Close tab (Ctrl+W)"
        aria-label="Close tab"
        onMouseDown={stop}
        onPointerDown={stop}
        onClick={() => closeTab(props.tab.id)}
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

function Omnibox() {
  let address!: HTMLInputElement;
  // True while the user types: pushed state must not overwrite their input.
  const [editing, setEditing] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  // Highlighted suggestion, -1 for none (Enter then uses the typed text).
  const [selected, setSelected] = createSignal(-1);
  const suggestions = () => (editing() && focused() ? ui.suggestions : []);

  const clearSuggestions = () => {
    setSelected(-1);
    send({ cmd: "suggest", input: "" });
  };
  const choose = (s: UiSuggestion) => {
    if (s.tab !== null) send({ cmd: "activate", id: s.tab, focus: true });
    else send({ cmd: "navigate", input: s.url });
    setEditing(false);
    clearSuggestions();
  };

  createEffect(() => {
    const url = ui.url;
    if (!editing()) address.value = shownAddress(url, focused());
  });

  createEffect(() => {
    if (focusAddress() === 0) return;
    setEditing(false);
    address.focus();
  });

  return (
    <div class="omnibox-wrap">
      <label class="omnibox" classList={{ loading: ui.loading, suggesting: suggestions().length > 0 }}>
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
          aria-autocomplete="list"
          aria-expanded={suggestions().length > 0}
          onFocus={() => {
            setFocused(true);
            address.value = shownAddress(ui.url, true);
            address.select();
          }}
          onInput={() => {
            setEditing(true);
            setSelected(-1);
            send({ cmd: "suggest", input: address.value });
          }}
          onBlur={() => {
            setEditing(false);
            setFocused(false);
            clearSuggestions();
          }}
          onKeyDown={(e) => {
            const list = suggestions();
            if (e.key === "ArrowDown" && list.length > 0) {
              e.preventDefault();
              setSelected((i) => (i + 1) % list.length);
            } else if (e.key === "ArrowUp" && list.length > 0) {
              e.preventDefault();
              setSelected((i) => (i <= 0 ? list.length - 1 : i - 1));
            } else if (e.key === "Enter") {
              const pick = list[selected()];
              if (pick) return choose(pick);
              // Read the input before `setEditing` lets the effect show the current URL.
              send({ cmd: "navigate", input: address.value });
              setEditing(false);
              clearSuggestions();
            } else if (e.key === "Escape") {
              setEditing(false);
              clearSuggestions();
              address.select();
            }
          }}
        />
        <Show when={ui.zoom !== 100}>
          <button
            class="zoom"
            title="Reset zoom (Ctrl+0)"
            aria-label={`Zoom ${ui.zoom}%, reset`}
            onClick={(e) => {
              e.preventDefault();
              send({ cmd: "zoom_reset" });
            }}
          >
            {ui.zoom}%
          </button>
        </Show>
      </label>
      <Show when={suggestions().length > 0}>
        <ul class="suggestions" role="listbox" aria-label="Suggestions">
          <For each={suggestions()}>
            {(s, i) => (
              <li
                class="suggestion"
                classList={{ selected: i() === selected() }}
                role="option"
                aria-selected={i() === selected()}
                // Keep focus in the address bar until the choice is made.
                onMouseDown={(e) => {
                  e.preventDefault();
                  choose(s);
                }}
                onMouseEnter={() => setSelected(i())}
              >
                <span class="suggestion-title">{s.title || shownAddress(s.url, false)}</span>
                <span class="suggestion-url">{s.tab !== null ? "Switch to tab" : shownAddress(s.url, true).replace(/^https?:\/\//, "")}</span>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

function FindBar() {
  let input!: HTMLInputElement;
  const close = () => {
    setFindOpen(false);
    send({ cmd: "stop_find" });
  };
  const find = (forward: boolean, next: boolean) => send({ cmd: "find", text: input.value, forward, next });

  createEffect(() => {
    if (focusFind() === 0) return;
    queueMicrotask(() => {
      input.focus();
      input.select();
    });
  });

  return (
    <div class="find" role="search">
      <input
        ref={input}
        type="text"
        spellcheck={false}
        autocomplete="off"
        placeholder="Find in page"
        aria-label="Find in page"
        onInput={() => find(true, false)}
        onKeyDown={(e) => {
          if (e.key === "Enter") find(!e.shiftKey, true);
          else if (e.key === "Escape") close();
        }}
      />
      <span class="find-count" aria-live="polite">
        {ui.find ? `${ui.find.current}/${ui.find.count}` : ""}
      </span>
      <button class="icon small" title="Previous match (Shift+Enter)" aria-label="Previous match" onClick={() => find(false, true)}>
        <ChevronUpIcon />
      </button>
      <button class="icon small" title="Next match (Enter)" aria-label="Next match" onClick={() => find(true, true)}>
        <ChevronDownIcon />
      </button>
      <button class="icon small" title="Close (Esc)" aria-label="Close find bar" onClick={close}>
        <CloseIcon size={12} />
      </button>
    </div>
  );
}

/** A page dialog or permission request, always naming the site that asks. */
function PromptSheet(props: { prompt: UiPrompt }) {
  let input: HTMLInputElement | undefined;
  let primary!: HTMLButtonElement;
  const answer = (accept: boolean) =>
    send({ cmd: "answer_prompt", id: props.prompt.id, accept, text: accept ? (input?.value ?? "") : "" });
  const site = () => shownAddress(props.prompt.origin, false) || props.prompt.origin || "This page";
  const labels = () => {
    switch (props.prompt.kind) {
      case "permission":
        return { accept: "Allow", decline: "Block" };
      case "leave":
        return { accept: "Leave", decline: "Stay" };
      case "alert":
        return { accept: "OK", decline: null };
      default:
        return { accept: "OK", decline: "Cancel" };
    }
  };
  onMount(() => queueMicrotask(() => (input ?? primary).focus()));

  return (
    <section class="sheet prompt" role="alertdialog" aria-label={`${site()} asks`}>
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site">{site()}</div>
      <p class="prompt-message">
        {props.prompt.kind === "permission" ? `wants to ${props.prompt.message}` : props.prompt.message}
      </p>
      <Show when={props.prompt.kind === "prompt"}>
        <input
          ref={input}
          class="prompt-input"
          type="text"
          value={props.prompt.defaultText}
          aria-label="Answer"
          onKeyDown={(e) => {
            if (e.key === "Enter") answer(true);
            else if (e.key === "Escape") answer(false);
          }}
        />
      </Show>
      <div class="prompt-actions">
        <Show when={labels().decline}>
          {(text) => (
            <button class="button" onClick={() => answer(false)}>
              {text()}
            </button>
          )}
        </Show>
        <button ref={primary} class="button primary" onClick={() => answer(true)}>
          {labels().accept}
        </button>
      </div>
    </section>
  );
}

/** Each workspace gets an icon and a tint by its position; styles.css has one
 *  `.space-N` tint per entry. */
const WORKSPACE_ICONS: readonly (() => JSX.Element)[] = [HomeIcon, BriefcaseIcon, BookIcon, CodeIcon, StarIcon, HeartIcon];
const WORKSPACE_STYLES = WORKSPACE_ICONS.length;

function WorkspaceIcon(props: { index: number }) {
  const glyph = WORKSPACE_ICONS[props.index % WORKSPACE_STYLES] ?? HomeIcon;
  return glyph();
}

/** Turns a workspace pill into a text field to rename it; Enter saves, Escape cancels. */
function renameWorkspace(pill: HTMLElement, id: number, name: string) {
  const input = document.createElement("input");
  input.className = "space-rename";
  input.value = name;
  input.setAttribute("aria-label", "Workspace name");
  let done = false;
  const finish = (save: boolean) => {
    if (done) return;
    done = true;
    const value = input.value.trim();
    input.replaceWith(pill);
    if (save && value && value !== name) send({ cmd: "rename_workspace", id, name: value });
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("blur", () => finish(true));
  pill.replaceWith(input);
  input.focus();
  input.select();
}

/** Whether the tab being dragged would drop after the last tab of `group`. */
function dropAtEnd(group: Group): boolean {
  const d = drag();
  if (!d?.moving || d.group !== group || d.before === undefined) return false;
  return d.before === groupEnd(ui.tabs, group) && !ui.tabs.some((t) => t.id === d.before && groupOf(t) === group);
}

function Sidebar() {
  const downloads = createSheet();
  let panel: HTMLElement | undefined;
  let downloadsButton!: HTMLButtonElement;
  const shown = () => ui.tabs.filter((t) => t.workspace === ui.activeWorkspace);
  const pinned = () => shown().filter((t) => t.pinned);
  const others = () => shown().filter((t) => !t.pinned);
  const downloading = () => ui.downloads.some((d) => d.state === "running");
  const setCompact = (compact: boolean) => send({ cmd: "set_compact", compact });

  createEffect(() => document.body.classList.toggle("compact", ui.compact));
  createEffect(() => document.body.classList.toggle("light", ui.light));
  // The compact sidebar is too narrow for the address bar, the find bar, sheets and
  // prompts: anything that needs them widens it first.
  createEffect(on(focusAddress, () => ui.compact && setCompact(false), { defer: true }));
  createEffect(() => {
    if (ui.compact && (findOpen() || ui.prompt)) setCompact(false);
  });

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
    // Track what moves the active row: the active id, the tab order and the layout.
    void ui.active;
    void ui.compact;
    void findOpen();
    void ui.tabs.map((t) => `${t.id}:${t.pinned}`).join();
    queueMicrotask(placeHighlight);
  });
  const resize = new ResizeObserver(placeHighlight);
  onMount(() => resize.observe(list));
  onCleanup(() => resize.disconnect());

  const spaces = createSheet();
  let spacesPanel: HTMLElement | undefined;
  let spacesButton!: HTMLButtonElement;
  const hideAll = () => {
    downloads.hide();
    spaces.hide();
    setTabMenu(null);
  };

  // Close sheets and menus on any click outside them. Clicks on the page never reach
  // this document, but they take focus from it, which `blur` reports.
  const onPointerDown = (e: PointerEvent) => {
    const target = e.target as Element;
    if (!(panel?.contains(target) || downloadsButton.contains(target))) downloads.hide();
    if (!(spacesPanel?.contains(target) || spacesButton.contains(target))) spaces.hide();
    if (!target.closest(".menu")) setTabMenu(null);
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") hideAll();
  };
  document.addEventListener("pointerdown", onPointerDown);
  document.addEventListener("keydown", onKeyDown);
  window.addEventListener("blur", hideAll);
  onCleanup(() => {
    document.removeEventListener("pointerdown", onPointerDown);
    document.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("blur", hideAll);
  });

  return (
    <>
      <div class="widgets" aria-label="Widgets">
        <ClockWidget />
        <SessionWidget tabs={ui.tabs} />
        <MediaWidget tabs={ui.tabs} active={ui.active} />
      </div>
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
      <button class="icon compact-only" title="Search or type a URL (Ctrl+L)" aria-label="Search or type a URL" onClick={() => setFocusAddress((n) => n + 1)}>
        <SearchIcon />
      </button>
      <Show when={findOpen()}>
        <FindBar />
      </Show>
      <Show when={pinned().length > 0}>
        <div class="pinned-grid" role="tablist" aria-label="Pinned tabs">
          <For each={pinned()}>{(tab) => <PinnedTile tab={tab} />}</For>
        </div>
      </Show>
      <div class="list" ref={list}>
        <span ref={highlight} class="highlight" aria-hidden="true" />
        <button class="row new-tab" title="New tab (Ctrl+T)" aria-label="New tab" onClick={() => send({ cmd: "new_tab" })}>
          <PlusIcon />
          <span class="title">New tab</span>
        </button>
        <div class="group" classList={{ "drop-end": dropAtEnd("others") }} role="tablist" aria-label="Tabs">
          <For each={others()}>{(tab) => <Tab tab={tab} />}</For>
        </div>
      </div>
      <Show when={downloads.mounted()}>
        <section ref={panel} class="sheet downloads" classList={{ closing: !downloads.open() }} aria-label="Downloads">
          <header class="sheet-header">
            <span class="grabber" aria-hidden="true" />
            <span class="sheet-title">Downloads</span>
            <button class="icon small" title="Open downloads folder" aria-label="Open downloads folder" onClick={() => send({ cmd: "show_downloads" })}>
              <FolderIcon />
            </button>
            <button class="icon small" title="Close" aria-label="Close downloads" onClick={downloads.hide}>
              <CloseIcon size={12} />
            </button>
          </header>
          <div class="sheet-list">
            <For each={[...ui.downloads].reverse()} fallback={<div class="empty">No downloads yet</div>}>
              {(item) => <Download item={item} />}
            </For>
          </div>
        </section>
      </Show>
      <Show when={spaces.mounted()}>
        <section ref={spacesPanel} class="sheet spaces-sheet" classList={{ closing: !spaces.open() }} aria-label="Workspaces">
          <header class="sheet-header">
            <span class="grabber" aria-hidden="true" />
            <span class="sheet-title">Workspaces</span>
            <button class="icon small" title="Close" aria-label="Close workspaces" onClick={spaces.hide}>
              <CloseIcon size={12} />
            </button>
          </header>
          <div class="sheet-list" role="tablist" aria-label="Workspaces">
            <For each={ui.workspaces}>
              {(w, i) => (
                <button
                  class="space-row"
                  classList={{ active: w.id === ui.activeWorkspace }}
                  role="tab"
                  aria-selected={w.id === ui.activeWorkspace}
                  title="Double-click to rename"
                  onClick={() => {
                    send({ cmd: "switch_workspace", id: w.id });
                    spaces.hide();
                  }}
                  onDblClick={(e) => renameWorkspace(e.currentTarget.querySelector(".space-label") ?? e.currentTarget, w.id, w.name)}
                >
                  <span class={`space-icon space-${i() % WORKSPACE_STYLES}`}>
                    <WorkspaceIcon index={i()} />
                  </span>
                  <span class="space-label">{w.name}</span>
                </button>
              )}
            </For>
            <button
              class="space-row add"
              onClick={() => {
                send({ cmd: "new_workspace" });
                spaces.hide();
              }}
            >
              <PlusIcon />
              <span class="space-label">New workspace</span>
            </button>
          </div>
        </section>
      </Show>
      <Show when={ui.prompt} keyed>
        {(prompt) => <PromptSheet prompt={prompt} />}
      </Show>
      <Show when={tabMenu()} keyed>
        {(menu) => <TabMenu menu={menu} />}
      </Show>
      <Show when={ui.split !== null}>
        <button class="chip" title="Show one page" onClick={() => send({ cmd: "close_split" })}>
          Close split view
        </button>
      </Show>
      {/* One click to change workspace (or Alt+1..9). The active one shows its name;
          the last button opens the sheet to create and rename. */}
      <div class="switcher" role="tablist" aria-label="Workspaces">
        <For each={ui.workspaces}>
          {(w, i) => (
            <button
              class={`switch space-${i() % WORKSPACE_STYLES}`}
              classList={{ active: w.id === ui.activeWorkspace }}
              role="tab"
              aria-selected={w.id === ui.activeWorkspace}
              aria-label={w.name}
              title={i() < 9 ? `${w.name} (Alt+${i() + 1})` : w.name}
              onClick={() => send({ cmd: "switch_workspace", id: w.id })}
            >
              <WorkspaceIcon index={i()} />
              <Show when={w.id === ui.activeWorkspace}>
                <span class="switch-label">{w.name}</span>
              </Show>
            </button>
          )}
        </For>
        <button
          ref={spacesButton}
          class="switch more"
          classList={{ open: spaces.open() }}
          title="Manage workspaces"
          aria-label="Manage workspaces"
          aria-expanded={spaces.open()}
          onClick={() => {
            if (spaces.open()) return spaces.hide();
            if (ui.compact) setCompact(false);
            downloads.hide();
            spaces.show();
          }}
        >
          <LayersIcon />
        </button>
      </div>
      <footer class="footer">
        <button
          ref={downloadsButton}
          class="icon"
          classList={{ open: downloads.open() }}
          title="Downloads"
          aria-label="Downloads"
          aria-expanded={downloads.open()}
          onClick={() => {
            if (downloads.open()) return downloads.hide();
            if (ui.compact) setCompact(false);
            spaces.hide();
            downloads.show();
          }}
        >
          <DownloadIcon />
          <Show when={downloading()}>
            <span class="badge" />
          </Show>
        </button>
        <span class="status" classList={{ visible: ui.status !== "" }} title={ui.status}>
          {ui.status}
        </span>
        <button
          class="icon"
          title={ui.light ? "Dark theme" : "Light theme"}
          aria-label={ui.light ? "Switch to the dark theme" : "Switch to the light theme"}
          onClick={() => send({ cmd: "set_theme", light: !ui.light })}
        >
          <Show when={ui.light} fallback={<SunIcon />}>
            <MoonIcon />
          </Show>
        </button>
        <button
          class="icon"
          title={ui.compact ? "Expand sidebar" : "Compact sidebar"}
          aria-label={ui.compact ? "Expand sidebar" : "Compact sidebar"}
          aria-pressed={ui.compact}
          onClick={() => setCompact(!ui.compact)}
        >
          <SidebarIcon />
        </button>
      </footer>
    </>
  );
}

render(() => <Sidebar />, document.body);
