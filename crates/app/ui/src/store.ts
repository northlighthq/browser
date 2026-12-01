// State shared by the sidebar's modules: the browser state pushed by the browser
// process and tabs collapsing before they close.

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
    // Replaced by the browser's first state; these are the defaults of `privacy::Choices`.
    privacy: {
      gpc: true,
      do_not_track: false,
      block_third_party_cookies: true,
      webrtc: "public_interface_only",
      component_updates: false,
      spellcheck: false,
      strip_tracking: true,
      strip_campaign: true,
    },
    filters: { lists: [], updating: false, error: null },
    downloadDir: "",
    customDownloadDir: false,
    memoryBudgetMb: null,
    addressBar: "sidebar",
    sidebarSide: "left",
    dockSide: "right",
  },
  settingsOpen: false,
  dockOpen: false,
  activeWorkspace: 0,
  split: null,
  containers: [],
  notice: null,
  shortcuts: [],
  gestures: [],
  recording: null,
  shortcutNotice: null,
  shield: { blocked: 0, applies: false, allowed: false },
  menu: null,
  card: null,
  passwords: { available: false, created: false, keyrings: [], autoLockMinutes: 15, logins: null, message: null },
  windowButtons: false,
});

/** Favicons arrive as PNGs re-encoded by the browser process; nothing else is shown. */
export const FAVICON_PREFIX = "data:image/png;base64,";

/** How long a closing tab collapses before it is closed, in ms; matches styles/tabs.css. */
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
