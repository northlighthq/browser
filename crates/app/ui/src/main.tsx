import { createEffect, createRoot, createSignal, For, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import { reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import { addressKind, formatBytes, shownAddress } from "./address";
import type { DownloadEntry } from "./bindings/DownloadEntry";
import type { UiPrompt } from "./bindings/UiPrompt";
import type { UiState } from "./bindings/UiState";
import type { UiSuggestion } from "./bindings/UiSuggestion";
import { send, subscribe } from "./bridge";
import { onEmptySpace, runGesture } from "./gestures";
import {
  BackIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  DownloadIcon,
  FolderIcon,
  ForwardIcon,
  GearIcon,
  HomeIcon,
  InsecureIcon,
  LockIcon,
  ReloadIcon,
  SearchIcon,
  MoonIcon,
  ShieldIcon,
  SidebarIcon,
  SunIcon,
} from "./icons";
import { SettingsView } from "./settings";
import "./shortcuts";
import { SpacesList, Switcher, COLOR_NAMES } from "./spaces";
import { closeTab, newTabMenu, setNewTabMenu, setTabMenu, setUi, tabMenu, ui } from "./store";
import "./styles.css";
import { captureRows, groupMenu, NewTabRow, PinnedGrid, setGroupMenu, shownTabs, TabRows } from "./tablist";
import { mountTopBar, TOP_BAR_HEIGHT, topBarShown } from "./topbar";
import { ClockWidget, MediaWidget, SessionWidget } from "./widgets";

declare global {
  // The latest state, read by the end-to-end tests through DevTools. The UI page is
  // never reachable from web content.
  var state: UiState;
}

/** How long a sheet's closing animation runs, in ms; matches styles.css. */
const SHEET_CLOSE_MS = 180;

// Requests from the browser to focus a field; each bump re-runs the effect that focuses.
const [focusAddress, setFocusAddress] = createSignal(0);
const [findOpen, setFindOpen] = createSignal(false);
const [focusFind, setFocusFind] = createSignal(0);

subscribe((message) => {
  if (message.type === "state") {
    globalThis.state = message;
    // Keyed by id: unchanged tabs keep their DOM nodes, changed fields update in place.
    const glide = captureRows();
    setUi(reconcile(message, { key: "id" }));
    // Solid updates the DOM synchronously; measure the new layout and animate from the old.
    glide();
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

/** Keeps a menu inside the sidebar and focuses its first item. */
function placeMenu(menu: HTMLElement, x: number, y: number) {
  // CSSOM properties are allowed by the Content-Security-Policy.
  menu.style.setProperty("--x", `${Math.max(6, Math.min(x, window.innerWidth - menu.offsetWidth - 6))}px`);
  menu.style.setProperty("--y", `${Math.max(6, Math.min(y, window.innerHeight - menu.offsetHeight - 6))}px`);
  menu.querySelector<HTMLButtonElement>("button")?.focus();
}

/** Actions for one tab, opened by right-clicking it. */
function TabMenu(props: { menu: { id: number; x: number; y: number } }) {
  let menu!: HTMLDivElement;
  const tab = () => ui.tabs.find((t) => t.id === props.menu.id);
  const others = () => ui.workspaces.filter((w) => w.id !== tab()?.workspace);
  const run = (action: () => void) => {
    action();
    setTabMenu(null);
  };
  onMount(() => placeMenu(menu, props.menu.x, props.menu.y));
  return (
    <Show when={tab()}>
      {(t) => (
        <div ref={menu} class="menu" role="menu" aria-label="Tab actions" onKeyDown={(e) => e.key === "Escape" && setTabMenu(null)}>
          <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "set_pinned", id: t().id, pinned: !t().pinned }))}>
            {t().pinned ? "Unpin tab" : "Pin tab"}
          </button>
          <Show when={!t().pinned}>
            <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "new_group", tab: t().id }))}>
              {t().session.kind === "private" ? "Add to new private group" : "Add to new group"}
            </button>
          </Show>
          <Show when={t().group !== null}>
            <button
              class="menu-item"
              role="menuitem"
              onClick={() => run(() => send({ cmd: "move_tab", id: t().id, before: null, workspace: null, group: null }))}
            >
              Remove from group
            </button>
          </Show>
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
          <Show when={others().length > 0}>
            <div class="menu-separator" />
            <div class="menu-label">Move to workspace</div>
            <For each={others()}>
              {(w) => (
                <button
                  class="menu-item"
                  role="menuitem"
                  data-color={w.color}
                  onClick={() =>
                    run(() => {
                      if (t().pinned) send({ cmd: "set_pinned", id: t().id, pinned: false });
                      send({ cmd: "move_tab", id: t().id, before: null, workspace: w.id, group: null });
                    })
                  }
                >
                  <span class="menu-dot" />
                  {w.name}
                </button>
              )}
            </For>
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

/** Actions for one group, opened by right-clicking its header. */
function GroupMenu(props: { menu: { id: number; x: number; y: number } }) {
  let menu!: HTMLDivElement;
  const group = () => ui.groups.find((g) => g.id === props.menu.id);
  const run = (action: () => void) => {
    action();
    setGroupMenu(null);
  };
  onMount(() => placeMenu(menu, props.menu.x, props.menu.y));
  return (
    <Show when={group()}>
      {(g) => (
        <div ref={menu} class="menu" role="menu" aria-label="Group actions" onKeyDown={(e) => e.key === "Escape" && setGroupMenu(null)}>
          <button
            class="menu-item"
            role="menuitem"
            onClick={() => run(() => send({ cmd: "set_group_collapsed", id: g().id, collapsed: !g().collapsed }))}
          >
            {g().collapsed ? "Expand group" : "Collapse group"}
          </button>
          <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "new_tab_in_group", group: g().id }))}>
            {g().private !== null ? "New private tab in group" : "New tab in group"}
          </button>
          <button
            class="menu-item"
            role="menuitem"
            onClick={() =>
              run(() => {
                const header = document.querySelector<HTMLElement>(`.group-header[data-group="${g().id}"] .title`);
                header?.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
              })
            }
          >
            Rename group
          </button>
          <div class="menu-swatches" role="radiogroup" aria-label="Group colour">
            <For each={COLOR_NAMES}>
              {(color) => (
                <button
                  class="swatch color-swatch"
                  classList={{ selected: g().color === color }}
                  data-color={color}
                  role="radio"
                  aria-checked={g().color === color}
                  aria-label={color}
                  onClick={() => run(() => send({ cmd: "set_group_color", id: g().id, color }))}
                />
              )}
            </For>
          </div>
          <div class="menu-separator" />
          <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "ungroup", id: g().id }))}>
            Ungroup
          </button>
          <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "close_group", id: g().id }))}>
            Close group
          </button>
        </div>
      )}
    </Show>
  );
}

/** The new-tab row's menu: a tab, a private tab, or a private group. */
function NewTabMenu(props: { menu: { x: number; y: number } }) {
  let menu!: HTMLDivElement;
  const run = (action: () => void) => {
    action();
    setNewTabMenu(null);
  };
  onMount(() => placeMenu(menu, props.menu.x, props.menu.y));
  return (
    <div ref={menu} class="menu" role="menu" aria-label="New tab" onKeyDown={(e) => e.key === "Escape" && setNewTabMenu(null)}>
      <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "new_tab" }))}>
        New tab
      </button>
      <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "new_private_tab" }))}>
        New private tab
      </button>
      <button class="menu-item" role="menuitem" onClick={() => run(() => send({ cmd: "new_private_group" }))}>
        New private group
      </button>
      <Show when={ui.containers.length > 0}>
        <div class="menu-separator" />
        <div class="menu-label">New tab in container</div>
        <For each={ui.containers}>
          {(c) => (
            <button
              class="menu-item"
              role="menuitem"
              data-color={c.color}
              onClick={() => run(() => send({ cmd: "new_container_tab", container: c.id }))}
            >
              <span class="menu-dot" />
              {c.name}
              <Show when={c.keyring}>
                <span class="menu-lock" title="Protected by a passphrase">
                  <LockIcon />
                </span>
              </Show>
            </button>
          )}
        </For>
      </Show>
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
        <Show when={ui.settings.adBlocking && ui.shield.applies && !focused()}>
          <button
            class="shield"
            classList={{ allowed: ui.shield.allowed }}
            title={
              ui.shield.allowed
                ? "Ads are allowed on this site until the browser closes. Click to block them again"
                : `${ui.shield.blocked} ${ui.shield.blocked === 1 ? "request" : "requests"} blocked on this page. Click to allow ads on this site until the browser closes`
            }
            aria-label={ui.shield.allowed ? "Block ads on this site again" : `${ui.shield.blocked} blocked; allow ads on this site`}
            onClick={(e) => {
              e.preventDefault();
              send({ cmd: "set_site_allowed", allowed: !ui.shield.allowed });
            }}
          >
            <ShieldIcon />
            <Show when={!ui.shield.allowed && ui.shield.blocked > 0}>
              <span class="shield-count">{ui.shield.blocked > 999 ? "999+" : ui.shield.blocked}</span>
            </Show>
          </button>
        </Show>
      </label>
      <Show when={suggestions().length > 0}>
        <ul class="suggestions" role="listbox" aria-label="Suggestions">
          <For each={suggestions()}>
            {(s, i) => (
              <li
                class="suggestion"
                classList={{ selected: i() === selected(), search: s.kind === "search" }}
                role="option"
                aria-selected={i() === selected()}
                // Keep focus in the address bar until the choice is made.
                onMouseDown={(e) => {
                  e.preventDefault();
                  choose(s);
                }}
                onMouseEnter={() => setSelected(i())}
              >
                <Show
                  when={s.kind === "search"}
                  fallback={
                    <>
                      <span class="suggestion-title">{s.title || shownAddress(s.url, false)}</span>
                      <span class="suggestion-url">{s.tab !== null ? "Switch to tab" : shownAddress(s.url, true).replace(/^https?:\/\//, "")}</span>
                    </>
                  }
                >
                  <span class="suggestion-title suggestion-query">
                    <SearchIcon />
                    {s.title}
                  </span>
                  <span class="suggestion-url">Search on {shownAddress(s.url, false)}</span>
                </Show>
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

/** Back, forward, reload or stop, and home: in the sidebar or the top bar. */
function Nav() {
  return (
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
  );
}

/**
 * The top bar's contents. The browser hides the bar while the settings are open, so
 * they mount when it shows and enter with their animation then.
 */
function TopBar(props: { doc: Document }) {
  createEffect(() => props.doc.body.classList.toggle("light", ui.light));
  createEffect(() => props.doc.body.classList.toggle("right", ui.settings.sidebarSide === "right"));
  return (
    <Show when={topBarShown() && !ui.settingsOpen}>
      <TopBarRow />
    </Show>
  );
}

function TopBarRow() {
  let row!: HTMLDivElement;
  // The bar cannot draw over the page, so it grows to show the suggestions, and keeps
  // its largest height while the address bar has the focus: the page then moves once
  // per search, not on every keystroke.
  let requested = TOP_BAR_HEIGHT;
  let focused = false;
  const fit = () => {
    const natural = Math.max(TOP_BAR_HEIGHT, Math.ceil(row.getBoundingClientRect().height));
    const height = focused ? Math.max(requested, natural) : natural;
    if (height === requested) return;
    requested = height;
    send({ cmd: "set_top_bar_height", height });
  };
  const resize = new ResizeObserver(fit);
  onMount(() => resize.observe(row));
  onCleanup(() => {
    resize.disconnect();
    if (requested !== TOP_BAR_HEIGHT) send({ cmd: "set_top_bar_height", height: TOP_BAR_HEIGHT });
  });
  return (
    <div
      ref={row}
      class="topbar-row"
      onFocusIn={() => (focused = true)}
      onFocusOut={() => {
        focused = false;
        queueMicrotask(fit);
      }}
    >
      <Nav />
      <Omnibox />
    </div>
  );
}

function Sidebar() {
  const downloads = createSheet();
  let panel: HTMLElement | undefined;
  let downloadsButton!: HTMLButtonElement;
  const downloading = () => ui.downloads.some((d) => d.state === "running");
  const setCompact = (compact: boolean) => send({ cmd: "set_compact", compact });

  createEffect(() => document.body.classList.toggle("compact", ui.compact));
  createEffect(() => document.body.classList.toggle("light", ui.light));
  // The compact sidebar is too narrow for the address bar, the find bar, sheets and
  // prompts: anything that needs them widens it first (the top bar has its own room).
  createEffect(on(focusAddress, () => ui.compact && !topBarShown() && setCompact(false), { defer: true }));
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
    void shownTabs().map((t) => `${t.id}:${t.pinned}:${t.group}`).join();
    void ui.groups.map((g) => `${g.id}:${g.collapsed}`).join();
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
    setGroupMenu(null);
    setNewTabMenu(null);
  };

  // Close sheets and menus on any click outside them. Clicks on the page never reach
  // this document, but they take focus from it, which `blur` reports.
  const onPointerDown = (e: PointerEvent) => {
    const target = e.target as Element;
    if (!(panel?.contains(target) || downloadsButton.contains(target))) downloads.hide();
    if (!(spacesPanel?.contains(target) || spacesButton.contains(target))) spaces.hide();
    if (!target.closest(".menu")) {
      setTabMenu(null);
      setGroupMenu(null);
      setNewTabMenu(null);
    }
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
      <Show when={!topBarShown()}>
        <Nav />
        <Omnibox />
        <button class="icon compact-only" title="Search or type a URL (Ctrl+L)" aria-label="Search or type a URL" onClick={() => setFocusAddress((n) => n + 1)}>
          <SearchIcon />
        </button>
      </Show>
      <Show when={findOpen()}>
        <FindBar />
      </Show>
      <PinnedGrid />
      <div
        class="list"
        ref={list}
        data-autoscroll
        // Middle-click and double-click on empty space run their gesture's binding. The
        // middle press itself is kept from scrolling or moving the focus.
        onMouseDown={(e) => e.button === 1 && onEmptySpace(e) && e.preventDefault()}
        onAuxClick={(e) => e.button === 1 && onEmptySpace(e) && runGesture("sidebar_empty_middle_click")}
        onDblClick={(e) => e.button === 0 && onEmptySpace(e) && runGesture("sidebar_empty_double_click")}
      >
        <span ref={highlight} class="highlight" aria-hidden="true" />
        <NewTabRow />
        <TabRows />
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
          <SpacesList onDone={spaces.hide} />
        </section>
      </Show>
      <Show when={ui.prompt} keyed>
        {(prompt) => <PromptSheet prompt={prompt} />}
      </Show>
      <Show when={!ui.prompt && ui.notice}>
        {(notice) => (
          <section class="sheet prompt notice" role="alert">
            <span class="grabber" aria-hidden="true" />
            <p class="prompt-message">{notice()}</p>
            <div class="prompt-actions">
              <button class="button primary" onClick={() => send({ cmd: "dismiss_notice" })}>
                OK
              </button>
            </div>
          </section>
        )}
      </Show>
      <Show when={tabMenu()} keyed>
        {(menu) => <TabMenu menu={menu} />}
      </Show>
      <Show when={groupMenu()} keyed>
        {(menu) => <GroupMenu menu={menu} />}
      </Show>
      <Show when={newTabMenu()} keyed>
        {(menu) => <NewTabMenu menu={menu} />}
      </Show>
      <Show when={ui.split !== null}>
        <button class="chip" title="Show one page" onClick={() => send({ cmd: "close_split" })}>
          Close split view
        </button>
      </Show>
      <Switcher
        manageOpen={spaces.open()}
        manageRef={(el) => (spacesButton = el)}
        onManage={() => {
          if (spaces.open()) return spaces.hide();
          if (ui.compact) setCompact(false);
          downloads.hide();
          spaces.show();
        }}
      />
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
        <button class="icon" title="Settings" aria-label="Settings" onClick={() => send({ cmd: "set_settings_open", open: true })}>
          <GearIcon />
        </button>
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

// With "follow the system" on, the theme tracks the system's colour scheme, which
// Chromium reports to this page through prefers-color-scheme.
createRoot(() =>
  createEffect(() => {
    if (!ui.settings.followSystem) return;
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const light = !dark.matches;
      if (light !== ui.light) send({ cmd: "set_theme", light });
    };
    apply();
    dark.addEventListener("change", apply);
    onCleanup(() => dark.removeEventListener("change", apply));
  }),
);

// Layout classes for the styles; set here, as the settings follow the sidebar's side too.
createRoot(() => {
  createEffect(() => document.body.classList.toggle("right", ui.settings.sidebarSide === "right"));
  createEffect(() => document.body.classList.toggle("top-bar", topBarShown()));
});

render(
  () => (
    <Show when={ui.settingsOpen} fallback={<Sidebar />}>
      <SettingsView />
    </Show>
  ),
  document.body,
);

mountTopBar((doc) => <TopBar doc={doc} />);
