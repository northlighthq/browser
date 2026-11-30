import { createEffect, createRoot, createSignal, For, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import { reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import { addressKind, formatBytes, shownAddress } from "./address";
import type { DownloadEntry } from "./bindings/DownloadEntry";
import type { UiPrompt } from "./bindings/UiPrompt";
import type { UiState } from "./bindings/UiState";
import type { UiSuggestion } from "./bindings/UiSuggestion";
import { send, subscribe } from "./bridge";
import {
  BackIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  DownloadIcon,
  FolderIcon,
  ForwardIcon,
  GlobeIcon,
  HomeIcon,
  InsecureIcon,
  LockIcon,
  ReloadIcon,
  SearchIcon,
  SidebarIcon,
  UserIcon,
  GearIcon,
  SunIcon,
  MoonIcon,
  CaretUpDownIcon,
} from "./icons";
import { drag } from "./interact";
import { ENGINES, SettingsView } from "./settings";
import { SpacesList, Switcher, COLOR_NAMES, WorkspaceIcon } from "./spaces";
import { closeTab, FAVICON_PREFIX, setTabMenu, setUi, tabMenu, ui } from "./store";
import "./styles.css";
import { groupMenu, NewTabRow, PinnedGrid, setGroupMenu, shownTabs, TabRows } from "./tablist";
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
              Add to new group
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
                  title={`${color.charAt(0).toUpperCase()}${color.slice(1)}`}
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

/** A row of the address bar's list: what Enter does with the typed text, or a suggestion. */
type Row = UiSuggestion | { kind: "typed"; text: string };

/** Mirrors the address bar's rule closely enough to label the first row: no spaces and a dot or scheme. */
const looksLikeAddress = (text: string) => !/\s/.test(text) && (/^[a-z][a-z0-9+.-]*:/i.test(text) || /\.[a-z]{2,}(\/|:|$)/i.test(text) || text.startsWith("localhost"));

const engineName = () => ENGINES.find((e) => e.value === ui.settings.search)?.label ?? "the web";

/**
 * The icon of a suggestion: an open tab's favicon, else the favicon of an open tab on the
 * same host (no favicon is stored for history), else a globe; the typed row shows what
 * Enter does.
 */
function SuggestionIcon(props: { row: Row }) {
  const favicon = () => {
    const row = props.row;
    if ("kind" in row) return undefined;
    const host = (url: string) => url.replace(/^[a-z]+:\/\/(www\.)?/i, "").split(/[/?#:]/)[0];
    const tab = ui.tabs.find((t) => t.id === row.tab) ?? ui.tabs.find((t) => host(t.url) === host(row.url) && t.favicon);
    return tab?.favicon?.startsWith(FAVICON_PREFIX) ? tab.favicon : undefined;
  };
  return (
    <Switch fallback={<GlobeIcon />}>
      <Match when={"kind" in props.row && !looksLikeAddress((props.row as { text: string }).text)}>
        <SearchIcon />
      </Match>
      <Match when={favicon()}>{(src) => <img class="favicon" alt="" src={src()} />}</Match>
    </Switch>
  );
}

function Omnibox() {
  let address!: HTMLInputElement;
  // True while the user types: pushed state must not overwrite their input.
  const [editing, setEditing] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  // Highlighted suggestion, -1 for none (Enter then uses the typed text).
  const [selected, setSelected] = createSignal(-1);
  const [typed, setTyped] = createSignal("");
  // The first row always says what Enter does with the typed text; history and open
  // tabs follow.
  const suggestions = (): Row[] =>
    editing() && focused() && typed().trim() !== "" ? [{ kind: "typed", text: typed().trim() }, ...ui.suggestions] : [];

  const clearSuggestions = () => {
    setSelected(-1);
    send({ cmd: "suggest", input: "" });
  };
  const choose = (s: Row) => {
    if ("kind" in s) send({ cmd: "navigate", input: s.text });
    else if (s.tab !== null) send({ cmd: "activate", id: s.tab, focus: true });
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
            setTyped(address.value);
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
        <div class="suggestions">
          <ul role="listbox" aria-label="Suggestions">
            <For each={suggestions()}>
              {(s, i) => (
                <li
                  class="suggestion"
                  classList={{ selected: i() === selected(), typed: "kind" in s }}
                  role="option"
                  aria-selected={i() === selected()}
                  title={"kind" in s ? undefined : (s as UiSuggestion).url}
                  // Keep focus in the address bar until the choice is made.
                  onMouseDown={(e) => {
                    e.preventDefault();
                    choose(s);
                  }}
                  onMouseEnter={() => setSelected(i())}
                >
                  <span class="suggestion-icon">
                    <SuggestionIcon row={s} />
                  </span>
                  <Show
                    when={"kind" in s && s}
                    fallback={
                      <span class="suggestion-text">
                        <span class="suggestion-title">{(s as UiSuggestion).title || shownAddress((s as UiSuggestion).url, false)}</span>
                        <span class="suggestion-url">{shownAddress((s as UiSuggestion).url, true).replace(/^https?:\/\//, "")}</span>
                      </span>
                    }
                  >
                    {(t) => (
                      <span class="suggestion-text">
                        <span class="suggestion-title">{t().text}</span>
                        <span class="suggestion-url">{looksLikeAddress(t().text) ? "Go to this address" : `Search with ${engineName()}`}</span>
                      </span>
                    )}
                  </Show>
                  <Show when={!("kind" in s) && (s as UiSuggestion).tab !== null}>
                    <span class="suggestion-badge">Open tab</span>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <div class="suggestions-hint" aria-hidden="true">
            <span>
              <kbd>↑</kbd>
              <kbd>↓</kbd> choose
            </span>
            <span>
              <kbd>Enter</kbd> open
            </span>
            <span>
              <kbd>Esc</kbd> close
            </span>
          </div>
        </div>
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

function Sidebar() {
  const downloads = createSheet();
  let panel: HTMLElement | undefined;
  let downloadsButton!: HTMLButtonElement;
  const downloading = () => ui.downloads.some((d) => d.state === "running");
  const setCompact = (compact: boolean) => send({ cmd: "set_compact", compact });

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
    void shownTabs().map((t) => `${t.id}:${t.pinned}:${t.group}`).join();
    void ui.groups.map((g) => `${g.id}:${g.collapsed}`).join();
    queueMicrotask(placeHighlight);
  });
  const resize = new ResizeObserver(placeHighlight);
  onMount(() => resize.observe(list));
  onCleanup(() => resize.disconnect());

  const spaces = createSheet();
  let spacesPanel: HTMLElement | undefined;
  let spacesButton: HTMLButtonElement | undefined;
  const profile = createSheet();
  let profilePanel: HTMLElement | undefined;
  let profileButton!: HTMLButtonElement;
  const workspace = () => ui.workspaces.find((w) => w.id === ui.activeWorkspace);

  // Sheets and menus need the expanded sidebar's width. Opened from the compact
  // sidebar, they widen it while open and make it compact again when they close.
  const [borrowed, setBorrowed] = createSignal(false);
  const open = (sheet: ReturnType<typeof createSheet>) => {
    for (const other of [downloads, spaces, profile]) if (other !== sheet) other.hide();
    // Shown first: the effect below would otherwise see the room borrowed with nothing
    // open and give it back at once.
    sheet.show();
    if (ui.compact) {
      setBorrowed(true);
      setCompact(false);
    }
  };
  const toggle = (sheet: ReturnType<typeof createSheet>) => (sheet.open() ? sheet.hide() : open(sheet));
  createEffect(() => {
    if (borrowed() && !downloads.open() && !spaces.open() && !profile.open()) {
      setBorrowed(false);
      setCompact(true);
    }
  });

  // The downloads sheet's height follows its header when dragged; dragged far down,
  // it closes.
  const resizeSheet = (e: PointerEvent) => {
    if (e.button !== 0 || (e.target as Element).closest("button") || !panel) return;
    const sheet = panel;
    const start = e.clientY;
    const height = sheet.offsetHeight;
    sheet.classList.add("resizing");
    const move = (m: PointerEvent) => {
      const h = Math.max(96, Math.min(window.innerHeight * 0.85, height + start - m.clientY));
      sheet.style.setProperty("--sheet-h", `${h}px`);
    };
    const up = (u: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      sheet.classList.remove("resizing");
      if (height + start - u.clientY < 110) {
        downloads.hide();
        setTimeout(() => sheet.style.removeProperty("--sheet-h"), SHEET_CLOSE_MS);
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const hideAll = () => {
    downloads.hide();
    spaces.hide();
    profile.hide();
    setTabMenu(null);
    setGroupMenu(null);
  };

  // Close sheets and menus on any click outside them. Clicks on the page never reach
  // this document, but they take focus from it, which `blur` reports.
  const onPointerDown = (e: PointerEvent) => {
    const target = e.target as Element;
    if (!(panel?.contains(target) || downloadsButton.contains(target))) downloads.hide();
    if (!(spacesPanel?.contains(target) || spacesButton?.contains(target))) spaces.hide();
    if (!(profilePanel?.contains(target) || profileButton.contains(target))) profile.hide();
    if (!target.closest(".menu")) {
      setTabMenu(null);
      setGroupMenu(null);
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
      <nav class="nav">
        <button
          class="icon sidebar-toggle"
          title={ui.compact ? "Expand sidebar" : "Compact sidebar"}
          aria-label={ui.compact ? "Expand sidebar" : "Compact sidebar"}
          aria-pressed={ui.compact}
          onClick={() => setCompact(!ui.compact)}
        >
          <SidebarIcon />
        </button>
        <span class="spacer" />
        <button class="icon back" title="Back (Alt+Left)" aria-label="Back" disabled={!ui.canGoBack} onClick={() => send({ cmd: "back" })}>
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
      <PinnedGrid />
      <div class="list" ref={list} data-autoscroll>
        <span ref={highlight} class="highlight" aria-hidden="true" />
        <NewTabRow />
        <TabRows />
      </div>
      <Show when={downloads.mounted()}>
        <section ref={panel} class="sheet downloads" classList={{ closing: !downloads.open() }} aria-label="Downloads">
          <header class="sheet-header resizable" title="Drag up or down to resize" onPointerDown={resizeSheet}>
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
      <Show when={tabMenu()} keyed>
        {(menu) => <TabMenu menu={menu} />}
      </Show>
      <Show when={groupMenu()} keyed>
        {(menu) => <GroupMenu menu={menu} />}
      </Show>
      <Show when={ui.split !== null}>
        <button class="chip" title="Show one page" onClick={() => send({ cmd: "close_split" })}>
          Close split view
        </button>
      </Show>
      {/* The compact sidebar always shows the workspaces; the expanded one shows them
          while a tab is dragged, so it can be dropped on one. */}
      <div class="spaces-rail" classList={{ "compact-only": drag()?.payload.kind !== "tab", dropping: drag()?.payload.kind === "tab" }}>
        <Switcher />
      </div>
      <Show when={profile.mounted()}>
        <section ref={profilePanel} class="popover profile-menu" classList={{ closing: !profile.open() }} role="menu" aria-label="Profile">
          <div class="profile-head">
            <span class="avatar large">
              <UserIcon />
            </span>
            <span class="profile-text">
              <span class="profile-name">Local profile</span>
              <span class="profile-note">No account, nothing is synced</span>
            </span>
          </div>
          <div class="menu-separator" />
          <button
            class="menu-item"
            role="menuitem"
            title="Open the settings"
            onClick={() => {
              profile.hide();
              send({ cmd: "set_settings_open", open: true });
            }}
          >
            <GearIcon />
            Settings
          </button>
          <button class="menu-item" role="menuitem" title="Switch between the light and dark theme" onClick={() => send({ cmd: "set_theme", light: !ui.light })}>
            <Show when={ui.light} fallback={<MoonIcon />}>
              <SunIcon />
            </Show>
            {ui.light ? "Dark theme" : "Light theme"}
          </button>
          <button
            class="menu-item"
            role="menuitem"
            title="Show only icons in the sidebar, or names too"
            onClick={() => {
              const compact = !(ui.compact || borrowed());
              setBorrowed(false);
              profile.hide();
              setCompact(compact);
            }}
          >
            <SidebarIcon />
            {ui.compact || borrowed() ? "Expand sidebar" : "Compact sidebar"}
          </button>
        </section>
      </Show>
      <footer class="footer">
        <button
          ref={profileButton}
          class="icon profile"
          classList={{ open: profile.open() }}
          title="Profile, settings and theme"
          aria-label="Profile menu"
          aria-haspopup="menu"
          aria-expanded={profile.open()}
          onClick={() => toggle(profile)}
        >
          <span class="avatar">
            <UserIcon />
          </span>
        </button>
        <Show
          when={ui.status === ""}
          fallback={
            <span class="status visible" title={ui.status}>
              {ui.status}
            </span>
          }
        >
          <button
            ref={spacesButton}
            class="workspace-button"
            classList={{ open: spaces.open() }}
            title="Switch, add or edit workspaces"
            aria-label={`Workspace ${workspace()?.name ?? ""}, change`}
            aria-expanded={spaces.open()}
            onClick={() => toggle(spaces)}
          >
            <Show when={workspace()}>{(w) => <WorkspaceIcon icon={w().icon} />}</Show>
            <span class="workspace-name">{workspace()?.name}</span>
            <CaretUpDownIcon />
          </button>
        </Show>
        <button
          ref={downloadsButton}
          class="icon"
          classList={{ open: downloads.open() }}
          title="Downloads"
          aria-label="Downloads"
          aria-expanded={downloads.open()}
          onClick={() => toggle(downloads)}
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

// The settings cover the whole window, so the compact layout never applies to them.
createRoot(() => {
  createEffect(() => document.body.classList.toggle("compact", ui.compact && !ui.settingsOpen));
  createEffect(() => document.body.classList.toggle("light", ui.light));
});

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

render(
  () => (
    <Show when={ui.settingsOpen} fallback={<Sidebar />}>
      <SettingsView />
    </Show>
  ),
  document.body,
);
