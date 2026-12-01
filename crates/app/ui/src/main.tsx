import { createEffect, createRoot, createSignal, For, type JSX, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import { Portal } from "solid-js/web";
import { reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import { addressKind, formatBytes, shownAddress } from "./app/address";
import type { DownloadEntry } from "./bindings/DownloadEntry";
import type { UiPrompt } from "./bindings/UiPrompt";
import type { UiState } from "./bindings/UiState";
import type { UiSuggestion } from "./bindings/UiSuggestion";
import { send, subscribe } from "./app/bridge";
import { emptySpaceClicks, runGesture } from "./app/gestures";
import {
  BackIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  DownloadIcon,
  FileIcon,
  FolderIcon,
  ForwardIcon,
  GlobeIcon,
  HomeIcon,
  InsecureIcon,
  MaximizeIcon,
  MinimizeIcon,
  OpenIcon,
  ReloadIcon,
  SearchIcon,
  ShieldFillIcon,
  SiteIcon,
  TrashIcon,
  UserIcon,
} from "./components/icons";
import { copyText, fieldMenuOpen, MenuLayer, menuOpen, onContextMenu, onPerform, perform, placeMenu } from "./overlays/menu";
import { SettingsView, performSetting } from "./settings/settings";
import { onPasswordCard, onRevealed, PasswordLayer } from "./overlays/passwords";
import { CardLayer, onSiteCard, openCard, openSiteCard, pressSiteIcon } from "./overlays/sitecard";
import "./settings/shortcuts";
import { deleteWorkspace, renameWorkspace, SpacesList, Switcher } from "./sidebar/spaces";
import { defaultEngine } from "./settings/engines";
import { FAVICON_PREFIX, applyLook, closeTab, setUi, ui } from "./app/store";
import "./styles/index.css";
import { captureRows, NewTabRow, PinnedGrid, renameGroup, rowsMoving, shownTabs, TabRows, viewedWorkspace } from "./sidebar/tablist";
import { mountDock } from "./layout/dock";
import { current, endSurface, mountSurface, onSurface, surfaceDoc, visible } from "./layout/surface";
import { mountTopBar, topBarShown } from "./layout/topbar";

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
  } else if (message.type === "surface") {
    placeMenu(message);
    void onSurface(message);
  } else if (message.type === "site_card") {
    onSiteCard(message);
  } else if (message.type === "password_card") {
    onPasswordCard(message);
  } else if (message.type === "password_revealed") {
    onRevealed(message);
  } else if (message.type === "perform") {
    perform(message.action, message.target, message.value);
  } else if (message.type === "copy") {
    copyText(message.text);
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
  // Dragged up by its header: it stays open through clicks elsewhere until it is
  // dragged down or closed.
  const [held, setHeld] = createSignal(false);
  return {
    open,
    mounted,
    held,
    setHeld,
    show: () => {
      setMounted(true);
      setOpen(true);
    },
    hide: () => {
      if (!open()) return;
      setHeld(false);
      setOpen(false);
      setTimeout(() => {
        if (!open()) setMounted(false);
      }, SHEET_CLOSE_MS);
    },
  };
}

function Download(props: { item: DownloadEntry }) {
  const [confirming, setConfirming] = createSignal(false);
  const percent = () => (props.item.total > 0 ? Math.round((props.item.received / props.item.total) * 100) : null);
  const size = () =>
    props.item.total > 0
      ? `${formatBytes(props.item.received)} of ${formatBytes(props.item.total)}`
      : formatBytes(props.item.received);
  return (
    <div class="download" classList={{ canceled: props.item.state === "canceled" }} data-download={props.item.id}>
      <span class="download-icon">
        <FileIcon />
      </span>
      <div class="download-body">
        <span class="name" title={props.item.name}>
          {props.item.name}
        </span>
        <Switch>
          <Match when={props.item.state === "running"}>
            <div
              class="download-bar"
              classList={{ unknown: percent() === null }}
              ref={(el) => createEffect(() => el.style.setProperty("--p", `${percent() ?? 30}%`))}
            >
              <span />
            </div>
            <span class="meta">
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
      </div>
      <div class="download-actions">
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

/**
 * A press on an address-bar icon leaves the keyboard focus where it is: focused, the
 * icon would put the bar in its focused look (`:focus-within`) whenever the UI view
 * got the focus back, and the card it opens takes the focus anyway.
 */
const keepFocus = (e: MouseEvent) => e.preventDefault();
/** The visible icon of an address-bar control, which its card is anchored to. */
const faceOf = (control: HTMLElement): HTMLElement => control.querySelector<HTMLElement>(".icon-face") ?? control;

/** How long the address field may lose the focus to the suggestions on the surface
 * before it counts as lost, in ms: a click there moves the focus to the surface. */
const BLUR_GRACE_MS = 60;

/**
 * The address field and its suggestions. In the top bar (`bar`) the suggestions are
 * drawn on the surface over the page, below the field, and the page never moves.
 */
/** A row of the address bar's list: what Enter does with the typed text, or a suggestion. */
type Row = UiSuggestion | { kind: "typed"; text: string };

/** The heading a row of the address bar's list goes under. */
type Group = "typed" | "tabs" | "history" | "search";
const GROUP_NAMES: Record<Group, string> = { typed: "", tabs: "Open tabs", history: "History", search: "Search suggestions" };
const groupOf = (row: Row): Group =>
  row.kind === "typed" ? "typed" : row.kind === "search" ? "search" : row.tab !== null ? "tabs" : "history";

/** Mirrors the address bar's rule closely enough to label the first row: no spaces and a dot or scheme. */
const looksLikeAddress = (text: string) =>
  !/\s/.test(text) && (/^[a-z][a-z0-9+.-]*:/i.test(text) || /\.[a-z]{2,}(\/|:|$)/i.test(text) || text.startsWith("localhost"));

/**
 * The icon of a row: an open tab's favicon, else the favicon of an open tab on the same
 * host (no favicon is stored for history), else a globe; searches show a magnifier.
 */
function SuggestionIcon(props: { row: Row }) {
  const favicon = () => {
    const row = props.row;
    if (row.kind === "typed" || row.kind === "search") return undefined;
    const host = (url: string) => url.replace(/^[a-z]+:\/\/(www\.)?/i, "").split(/[/?#:]/)[0];
    const tab = ui.tabs.find((t) => t.id === row.tab) ?? ui.tabs.find((t) => host(t.url) === host(row.url) && t.favicon);
    return tab?.favicon?.startsWith(FAVICON_PREFIX) ? tab.favicon : undefined;
  };
  const searches = () => props.row.kind === "search" || (props.row.kind === "typed" && !looksLikeAddress(props.row.text));
  return (
    <Switch fallback={<GlobeIcon />}>
      <Match when={searches()}>
        <SearchIcon />
      </Match>
      <Match when={favicon()}>{(src) => <img class="favicon" alt="" src={src()} />}</Match>
    </Switch>
  );
}

function Omnibox(props: { bar?: boolean }) {
  let address!: HTMLInputElement;
  let wrap!: HTMLDivElement;
  // The focus went to the surface (a click on a suggestion); the field's state stays.
  let away = false;
  // True while the user types: pushed state must not overwrite their input.
  const [editing, setEditing] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  // Highlighted suggestion, -1 for none (Enter then uses the typed text).
  const [selected, setSelected] = createSignal(-1);
  const [typed, setTyped] = createSignal("");
  // The first row always says what Enter does with the typed text; history, open tabs
  // and the engine's suggestions follow.
  const suggestions = (): Row[] =>
    editing() && focused() && typed().trim() !== "" ? [{ kind: "typed", text: typed().trim() }, ...ui.suggestions] : [];

  const clearSuggestions = () => {
    setSelected(-1);
    send({ cmd: "suggest", input: "" });
  };
  const choose = (s: Row) => {
    if (s.kind === "typed") send({ cmd: "navigate", input: s.text });
    else if (s.tab !== null) send({ cmd: "activate", id: s.tab, focus: true });
    else send({ cmd: "navigate", input: s.url });
    setEditing(false);
    if (away) setFocused(false);
    away = false;
    clearSuggestions();
  };
  const blurred = () => {
    away = false;
    setEditing(false);
    setFocused(false);
    clearSuggestions();
    // The view lost the focus (to the page) while the field had it. Chromium gives the
    // focus back to the field with the next press anywhere in this view, even on the
    // shield or the lock, which would start an edit nobody asked for.
    const doc = address.ownerDocument;
    setTimeout(() => {
      if (doc.activeElement === address && !doc.hasFocus()) address.blur();
    }, 0);
  };

  createEffect(() => {
    const url = ui.url;
    if (!editing()) address.value = shownAddress(url, focused());
  });

  // Only requests made while this field exists: a field mounted later (the address bar
  // moved between the sidebar and the top bar) must not take an old request as its own.
  createEffect(
    on(
      focusAddress,
      () => {
        setEditing(false);
        // Hidden in the compact sidebar, which widens first: the field takes the focus
        // once it is shown (a hidden field refuses it silently).
        if (address.checkVisibility()) address.focus();
        else focusWhenShown = true;
      },
      { defer: true },
    ),
  );
  let focusWhenShown = false;
  createEffect(
    on(
      () => ui.compact,
      (compact) => {
        if (compact || !focusWhenShown) return;
        focusWhenShown = false;
        requestAnimationFrame(() => address.focus());
      },
      { defer: true },
    ),
  );

  const List = (props: { listRef?: (el: HTMLElement) => void }) => (
    <div ref={props.listRef} class="suggestions">
      <ul role="listbox" aria-label="Suggestions">
        <For each={suggestions()}>
          {(s, i) => (
            <>
            <Show when={i() > 0 && groupOf(s) !== groupOf(suggestions()[i() - 1] ?? s)}>
              <li class="suggestion-group" role="presentation">
                {GROUP_NAMES[groupOf(s)]}
              </li>
            </Show>
            <li
              class="suggestion"
              classList={{ selected: i() === selected(), search: s.kind === "search", typed: s.kind === "typed" }}
              role="option"
              aria-selected={i() === selected()}
              title={s.kind === "typed" ? undefined : s.url}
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
              <span class="suggestion-text">
                <Switch>
                  <Match when={s.kind === "typed" && s}>
                    {(t) => (
                      <>
                        <span class="suggestion-title">{t().text}</span>
                        <span class="suggestion-url">{looksLikeAddress(t().text) ? "Go to this address" : `Search with ${defaultEngine().name}`}</span>
                      </>
                    )}
                  </Match>
                  <Match when={s.kind === "search" && (s as UiSuggestion)}>
                    {(q) => (
                      <>
                        <span class="suggestion-title">{q().title}</span>
                        <span class="suggestion-url">Search on {shownAddress(q().url, false)}</span>
                      </>
                    )}
                  </Match>
                  <Match when={s as UiSuggestion}>
                    {(p) => (
                      <>
                        <span class="suggestion-title">{p().title || shownAddress(p().url, false)}</span>
                        <span class="suggestion-url">{shownAddress(p().url, true).replace(/^https?:\/\//, "")}</span>
                      </>
                    )}
                  </Match>
                </Switch>
              </span>
              <Show when={s.kind !== "typed" && (s as UiSuggestion).tab !== null}>
                <span class="suggestion-badge">Open tab</span>
              </Show>
            </li>
            </>
          )}
        </For>
      </ul>
    </div>
  );

  // The browser has just pasted into the field (its menu's "Paste and go").
  onPerform("address.paste_and_go", () => {
    send({ cmd: "navigate", input: address.value });
    setEditing(false);
    clearSuggestions();
  });

  return (
    <div ref={wrap} class="omnibox-wrap">
      {/* Not a label: a label gives the field the focus on a click on any icon in it, or
          next to one. Only the field itself starts editing; a press on the bar's own
          background (its padding, the gaps between icons) leaves the focus where it is. */}
      <div
        class="omnibox"
        classList={{ loading: ui.loading, suggesting: suggestions().length > 0 }}
        onMouseDown={(e) => {
          if (e.target === e.currentTarget) e.preventDefault();
        }}
      >
        <Show when={addressKind(ui.url, focused()) !== "search"} fallback={<SearchIcon />}>
          {/* The control reaches from the bar's start to the field's text; only the icon
              (its face) highlights, and the card is anchored to the face. */}
          <button
            class="site-button"
            classList={{ open: openCard() === "lock", insecure: addressKind(ui.url, false) === "insecure" }}
            title="Connection, certificate and site data"
            aria-label={addressKind(ui.url, false) === "secure" ? "Connection is encrypted; show details" : "Connection is not secure; show details"}
            aria-haspopup="dialog"
            aria-expanded={openCard() === "lock"}
            onMouseDown={(e) => {
              keepFocus(e);
              pressSiteIcon("lock");
            }}
            onClick={(e) => openSiteCard("lock", faceOf(e.currentTarget), !!props.bar)}
          >
            <span class="icon-face">
              <Show when={addressKind(ui.url, false) === "secure"} fallback={<InsecureIcon />}>
                <SiteIcon />
              </Show>
            </span>
          </button>
        </Show>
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
            // Back from the suggestions or a menu on the surface: as it was left.
            if (away || fieldMenuOpen()) {
              away = false;
              return;
            }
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
            // The focus going to the surface (a click on a suggestion, or on the field's
            // menu) keeps the field as it is until it is clear where the focus went.
            const doc = surfaceDoc();
            if (doc && (fieldMenuOpen() || (props.bar && suggestions().length > 0))) {
              away = true;
              setTimeout(() => {
                if (away && !doc.hasFocus() && !fieldMenuOpen()) blurred();
              }, BLUR_GRACE_MS);
              return;
            }
            blurred();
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
            classList={{ allowed: ui.shield.allowed, open: openCard() === "shield" }}
            title={
              ui.shield.allowed
                ? "Ads are allowed on this site until the browser closes"
                : `${ui.shield.blocked} ${ui.shield.blocked === 1 ? "request" : "requests"} blocked on this page`
            }
            aria-label={ui.shield.allowed ? "Ads allowed on this site; show blocking" : `${ui.shield.blocked} blocked; show blocking on this site`}
            aria-haspopup="dialog"
            aria-expanded={openCard() === "shield"}
            onMouseDown={(e) => {
              keepFocus(e);
              pressSiteIcon("shield");
            }}
            onClick={(e) => openSiteCard("shield", faceOf(e.currentTarget), !!props.bar)}
          >
            {/* The control reaches from the icon to the bar's end; only the face highlights. */}
            <span class="icon-face">
              <ShieldFillIcon />
              <Show when={!ui.shield.allowed && ui.shield.blocked > 0}>
                <span class="shield-count">{ui.shield.blocked > 999 ? "999+" : ui.shield.blocked}</span>
              </Show>
            </span>
          </button>
        </Show>
      </div>
      <Show when={suggestions().length > 0}>
        <Show when={props.bar} fallback={<List />}>
          <Dropdown wrap={wrap} items={suggestions} list={(ref) => <List listRef={ref} />} />
        </Show>
      </Show>
    </div>
  );
}

/**
 * The top bar's suggestions, drawn on the surface over the page, below the address
 * field. The browser sizes the surface to the list as it grows and shrinks; the page
 * below never moves.
 */
function Dropdown(props: {
  wrap: HTMLElement;
  items: () => unknown[];
  list: (ref: (el: HTMLElement) => void) => JSX.Element;
}) {
  let list: HTMLElement | undefined;
  let observer: ResizeObserver | undefined;
  // Set when the dropdown goes away: a placement queued just before (the list changed
  // as it closed) must not ask for the surface again after the cleanup gave it back.
  let gone = false;
  const place = () => {
    if (!list || gone) return;
    const field = props.wrap.getBoundingClientRect();
    send({
      cmd: "place_dropdown",
      area: [Math.round(field.left), Math.round(field.bottom + 4), Math.round(field.width), Math.ceil(list.getBoundingClientRect().height)],
    });
  };
  const mount = () => surfaceDoc()?.getElementById("dropdown-layer") ?? undefined;
  // A menu on the surface made the suggestions wait; they come back when it closes.
  createEffect(on(menuOpen, (open) => open || place(), { defer: true }));
  // Placed again when the list changes. The resize observer below also follows changes
  // of its own, but it reports only while the surface draws, which it may not do while
  // put away outside the window (X11).
  createEffect(on(props.items, () => queueMicrotask(place)));
  createEffect(() => {
    const use = current();
    if (!list || !use?.dropdown) return;
    const at = use.panels[0];
    if (!at) return;
    list.style.setProperty("--menu-x", `${at.x}px`);
    list.style.setProperty("--menu-y", `${at.y}px`);
  });
  onCleanup(() => {
    gone = true;
    observer?.disconnect();
    send({ cmd: "place_dropdown", area: null });
    const use = current();
    if (use?.dropdown) endSurface(use.token, false);
  });
  return (
    <Show when={mount()}>
      {(layer) => (
        <Portal mount={layer()}>
          {props.list((el) => {
            list = el;
            el.style.setProperty("--dropdown-width", `${Math.round(props.wrap.getBoundingClientRect().width)}px`);
            // Created from the surface's own window: Chromium delivers resize
            // observations in the observing realm's frames, and this page may not draw
            // while the surface does.
            const Observer = (el.ownerDocument.defaultView as (Window & typeof globalThis) | null)?.ResizeObserver ?? ResizeObserver;
            observer = new Observer(place);
            observer.observe(el);
          })}
        </Portal>
      )}
    </Show>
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
/** Home, back, forward and reload, at the left of the top bar. */
function Nav() {
  return (
    <nav class="nav">
      <button class="icon" title="Home" aria-label="Home" onClick={() => send({ cmd: "home" })}>
        <HomeIcon />
      </button>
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
    </nav>
  );
}

/** What the surface over the window shows: the open menu, or the top bar's suggestions. */
function Surface(props: { doc: Document }) {
  createEffect(() => props.doc.body.classList.toggle("light", ui.light));
  createEffect(() => applyLook(props.doc));
  // Animations start when the surface is shown, not while it is drawn out of sight.
  createEffect(() => props.doc.body.classList.toggle("shown", visible()));
  // The suggestions show only while the surface is theirs (a menu can take it).
  createEffect(() => props.doc.body.classList.toggle("dropdown", current()?.dropdown === true));
  return (
    <>
      <MenuLayer doc={props.doc} />
      <CardLayer doc={props.doc} />
      <PasswordLayer doc={props.doc} />
      <div class="dropdown-layer" id="dropdown-layer" />
    </>
  );
}

/**
 * The top bar: the window's title bar across its whole width. The navigation buttons at
 * the left, the address field in the middle when the settings put it there, and the
 * window buttons at the right where the window has no frame of its own. Its empty space
 * moves the window (`app-region: drag` in styles.css).
 */
function TopBar(props: { doc: Document }) {
  createEffect(() => props.doc.body.classList.toggle("light", ui.light));
  createEffect(() => applyLook(props.doc));
  createEffect(() => props.doc.body.classList.toggle("right", ui.settings.sidebarSide === "right"));
  createEffect(() => props.doc.body.classList.toggle("sidebar-compact", ui.compact));
  return (
    <div class="topbar-row">
      <Nav />
      <div class="topbar-middle">
        <Show when={topBarShown() && !ui.settingsOpen}>
          <Omnibox bar />
        </Show>
      </div>
      <Show when={ui.windowButtons}>
        <div class="window-buttons">
          <button class="window-button" title="Minimize" aria-label="Minimize" onClick={() => send({ cmd: "minimize_window" })}>
            <MinimizeIcon />
          </button>
          <button
            class="window-button"
            title="Maximize or restore"
            aria-label="Maximize or restore"
            onClick={() => send({ cmd: "toggle_maximize_window" })}
          >
            <MaximizeIcon />
          </button>
          <button class="window-button close" title="Close" aria-label="Close" onClick={() => send({ cmd: "close_window" })}>
            <CloseIcon size={14} />
          </button>
        </div>
      </Show>
    </div>
  );
}

function Sidebar() {
  const downloads = createSheet();
  let panel: HTMLElement | undefined;
  let downloadsButton!: HTMLButtonElement;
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
  const setCompact = (compact: boolean) => send({ cmd: "set_compact", compact });
  const emptyClicks = emptySpaceClicks();

  // The compact sidebar is too narrow for the address bar, the find bar, sheets and
  // prompts: anything that needs them widens it first (the top bar has its own room).
  createEffect(on(focusAddress, () => ui.compact && !topBarShown() && setCompact(false), { defer: true }));
  createEffect(() => {
    if (ui.compact && (findOpen() || ui.prompt)) setCompact(false);
  });

  // One highlight for the active tab that slides between rows instead of each row
  // painting its own background. It is positioned through CSSOM properties, which the
  // page's Content-Security-Policy allows (inline style attributes are not).
  // While rows move under a drag, it belongs to the active tab, not to a slot: the active
  // row paints it and it is hidden (styles.css); the landing puts it back (tablist.tsx).
  let list!: HTMLDivElement;
  let highlight!: HTMLSpanElement;
  const placeHighlight = () => {
    if (rowsMoving()) return;
    const row = list.querySelector<HTMLElement>(`.tab[data-id="${ui.active}"]`);
    highlight.classList.toggle("visible", !!row);
    if (!row) return;
    // The density changes the row's height without moving any row: the highlight
    // follows the active row's size.
    if (row !== watchedRow) {
      if (watchedRow) rowResize.unobserve(watchedRow);
      watchedRow = row;
      rowResize.observe(row);
    }
    highlight.style.setProperty("--y", `${row.offsetTop}px`);
    highlight.style.setProperty("--h", `${row.offsetHeight}px`);
  };
  let watchedRow: HTMLElement | undefined;
  const rowResize = new ResizeObserver(() => placeHighlight());
  createEffect(() => {
    // Track what moves the active row: the active id, the tab order and the layout.
    void ui.active;
    void ui.compact;
    void findOpen();
    void shownTabs().map((t) => `${t.id}:${t.pinned}:${t.group}`).join();
    void ui.groups.map((g) => `${g.id}:${g.collapsed}`).join();
    void rowsMoving();
    queueMicrotask(placeHighlight);
  });
  const resize = new ResizeObserver(placeHighlight);
  onMount(() => resize.observe(list));

  // Switching workspaces slides the tab list in from the side of the new workspace (by
  // its place in the switcher); coming back from the settings fades the sidebar in.
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  createEffect(
    on(
      viewedWorkspace,
      (now, before) => {
        if (before === undefined || reduced.matches) return;
        const at = (id: number) => ui.workspaces.findIndex((w) => w.id === id);
        const from = at(now) > at(before) ? 28 : -28;
        list.animate(
          [
            { transform: `translateX(${from}px)`, opacity: 0 },
            { transform: "none", opacity: 1 },
          ],
          { duration: 240, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" },
        );
      },
      { defer: true },
    ),
  );
  onMount(() => {
    if (reduced.matches) return;
    document.body.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: "ease-out" });
  });
  onCleanup(() => resize.disconnect());

  // A sheet's header snaps it: dragged up, it becomes tall and is held open through
  // clicks elsewhere (see `createSheet`); dragged down, a tall sheet goes back to its
  // size and a sheet at its size closes. It follows the pointer only a little meanwhile.
  const resizeSheet = (e: PointerEvent, owner: ReturnType<typeof createSheet>, el: HTMLElement | undefined) => {
    if (e.button !== 0 || (e.target as Element).closest("button") || !el) return;
    const sheet = el;
    const start = e.clientY;
    sheet.classList.add("resizing");
    const move = (m: PointerEvent) => {
      const pull = Math.max(-24, Math.min(24, (start - m.clientY) / 4));
      sheet.style.setProperty("translate", `0 ${-pull}px`);
    };
    const up = (u: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      sheet.classList.remove("resizing");
      sheet.style.removeProperty("translate");
      const moved = start - u.clientY;
      if (moved > 24) {
        sheet.classList.add("tall");
        owner.setHeld(true);
      } else if (moved < -24) {
        if (sheet.classList.contains("tall")) {
          sheet.classList.remove("tall");
          owner.setHeld(false);
        } else {
          owner.hide();
        }
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const spaces = createSheet();
  let spacesPanel: HTMLElement | undefined;
  let spacesButton: HTMLButtonElement | undefined;
  const hideAll = () => {
    downloads.hide();
    spaces.hide();
  };
  const showSpaces = () => {
    if (ui.compact) setCompact(false);
    downloads.hide();
    spaces.show();
  };
  // Menu entries that need the workspaces sheet open; it renders before the next task.
  onPerform("workspace.manage", showSpaces);
  onPerform("workspace.rename", (target) => {
    showSpaces();
    if (target?.kind === "workspace") setTimeout(() => renameWorkspace(target.id));
  });
  onPerform("workspace.delete", (target) => {
    if (target?.kind !== "workspace") return;
    showSpaces();
    setTimeout(() => deleteWorkspace(target.id));
  });

  // Close sheets and menus on any click outside them. Clicks on the page never reach
  // this document, but they take focus from it, which `blur` reports.
  const onPointerDown = (e: PointerEvent) => {
    const target = e.target as Element;
    if (!(downloads.held() || panel?.contains(target) || downloadsButton.contains(target))) downloads.hide();
    // A choice in a menu can open the workspaces sheet: the click that made it does
    // not count as a click outside.
    if (!(spaces.held() || spacesPanel?.contains(target) || spacesButton?.contains(target) || target.closest(".menu"))) spaces.hide();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") hideAll();
  };
  document.addEventListener("pointerdown", onPointerDown);
  document.addEventListener("keydown", onKeyDown);
  // The focus moving into a menu opened from a sheet does not close the sheet.
  const onBlur = () => {
    if (menuOpen()) return;
    if (!downloads.held()) downloads.hide();
    if (!spaces.held()) spaces.hide();
  };
  window.addEventListener("blur", onBlur);
  onCleanup(() => {
    document.removeEventListener("pointerdown", onPointerDown);
    document.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("blur", onBlur);
  });

  return (
    <>
      <Show when={!topBarShown()}>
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
        classList={{ moving: rowsMoving() }}
        ref={list}
        data-autoscroll
        // Middle-click and double-click on empty space run their gesture's binding. The
        // middle press itself is kept from scrolling or moving the focus.
        onMouseDown={(e) => emptyClicks.press(e) && e.button === 1 && e.preventDefault()}
        onAuxClick={(e) => emptyClicks.middle(e) && runGesture("sidebar_empty_middle_click")}
        onDblClick={(e) => emptyClicks.double(e) && runGesture("sidebar_empty_double_click")}
      >
        <span ref={highlight} class="highlight" aria-hidden="true" />
        <NewTabRow />
        <TabRows />
      </div>
      <Show when={downloads.mounted()}>
        <section ref={panel} class="sheet downloads" classList={{ closing: !downloads.open() }} aria-label="Downloads">
          <header
            class="sheet-header resizable"
            title="Drag up to keep it open, down to close it"
            onPointerDown={(e) => resizeSheet(e, downloads, panel)}
          >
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
          <header
            class="sheet-header resizable"
            title="Drag up to keep it open, down to close it"
            onPointerDown={(e) => resizeSheet(e, spaces, spacesPanel)}
          >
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
      <Show when={ui.split !== null}>
        <button class="chip" title="Show one page" onClick={() => send({ cmd: "close_split" })}>
          Close split view
        </button>
      </Show>
      <span class="status" classList={{ visible: ui.status !== "" }} title={ui.status} aria-live="polite">
        {ui.status}
      </span>
      <footer class="footer">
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
        <Switcher
          manageOpen={spaces.open()}
          manageRef={(el) => (spacesButton = el)}
          onManage={() => (spaces.open() ? spaces.hide() : showSpaces())}
        />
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
            <span
              class="download-ring"
              ref={(el) => createEffect(() => el.style.setProperty("--p", String(downloadProgress())))}
            />
          </Show>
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

// Menu actions this page carries out itself.
onPerform("tab.close", (target) => target?.kind === "tab" && closeTab(target.id));
onPerform("group.rename", (target) => target?.kind === "group" && renameGroup(target.id));
for (const action of ["setting.toggle", "setting.choose", "setting.reset"]) {
  onPerform(action, (target, value) => target?.kind === "setting" && performSetting(action, target.key, value));
}
document.addEventListener("contextmenu", onContextMenu);

// The settings cover the whole window, so the compact layout never applies to them.
createRoot(() => {
  createEffect(() => document.body.classList.toggle("compact", ui.compact && !ui.settingsOpen));
  createEffect(() => document.body.classList.toggle("light", ui.light));
  createEffect(() => applyLook(document));
});

render(
  () => (
    <>
      <Show when={ui.settingsOpen} fallback={<Sidebar />}>
        <SettingsView />
      </Show>
    </>
  ),
  document.body,
);

mountTopBar((doc) => <TopBar doc={doc} />);
mountSurface((doc) => <Surface doc={doc} />);
mountDock();
