// State shared by the sidebar's modules: the browser state pushed by the browser
// process, tabs collapsing before they close, and the open context menu.

import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import type { UiState } from "./bindings/UiState";
import { send } from "./bridge";

/** The browser state, updated in place by `main.tsx` on every push (keyed by id). */
export const [ui, setUi] = createStore<UiState>({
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
  groups: [],
  settings: {
    search: "duck_duck_go",
    customEngines: [],
    remoteSuggestions: false,
    followSystem: false,
    adBlocking: true,
    filters: { lists: [], updating: false, error: null },
    downloadDir: "",
    customDownloadDir: false,
    memoryBudgetMb: null,
    addressBar: "sidebar",
    sidebarSide: "left",
  },
  settingsOpen: false,
  activeWorkspace: 0,
  split: null,
  containers: [],
  notice: null,
  shortcuts: [],
  gestures: [],
  recording: null,
  shortcutNotice: null,
  shield: { blocked: 0, applies: false, allowed: false },
});

/** Favicons arrive as PNGs re-encoded by the browser process; nothing else is shown. */
export const FAVICON_PREFIX = "data:image/png;base64,";

/** How long a closing tab collapses before it is closed, in ms; matches styles.css. */
const TAB_CLOSE_MS = 160;

// Tabs collapsing before they close. The browser closes them after the animation.
export const [closing, setClosing] = createSignal<ReadonlySet<number>>(new Set());

export function closeTab(id: number) {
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

/** The tab whose context menu is open, and where the pointer was. */
export const [tabMenu, setTabMenu] = createSignal<{ id: number; x: number; y: number } | null>(null);

export function openTabMenu(e: MouseEvent, id: number) {
  e.preventDefault();
  setTabMenu({ id, x: e.clientX, y: e.clientY });
}

/** The new-tab row's context menu, open where the pointer was. */
export const [newTabMenu, setNewTabMenu] = createSignal<{ x: number; y: number } | null>(null);
