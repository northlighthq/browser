// State shared by the sidebar's modules: the browser state pushed by the browser
// process and tabs collapsing before they close.

import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import type { UiState } from "../bindings/UiState";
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
    newTabPosition: "bottom",
    dockSide: "right",
    accent: "blue",
    density: "normal",
    corners: "normal",
    glass: true,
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
  passwords: { available: false, created: false, keyrings: [], autoLockMinutes: 15, logins: null, review: [], message: null },
  restoreOffer: null,
  lockedSaves: null,
  windowButtons: false,
});

/** The target of the link under the pointer in the active tab, sent apart from the state. */
export const [status, setStatus] = createSignal("");

/** Favicons arrive as PNGs re-encoded by the browser process; nothing else is shown. */
export const FAVICON_PREFIX = "data:image/png;base64,";

/**
 * Tabs' favicons by tab id. They arrive apart from the state, and only when one changes
 * (`main.tsx`), since they are most of its size.
 */
export const [favicons, setFavicons] = createStore<Record<number, string>>({});

/** The favicon of tab `id`, if it has one the UI shows. */
export const faviconOf = (id: number): string | undefined => {
  const favicon = favicons[id];
  return favicon?.startsWith(FAVICON_PREFIX) ? favicon : undefined;
};

/** Marks `doc`'s body with the chosen accent, density, corners and glass (styles/appearance.css). */
export function applyLook(doc: Document) {
  const body = doc.body;
  // The theme counts too: its class is set beside this (`bodyClass`), in the same task.
  const look = [ui.settings.accent, ui.settings.density, ui.settings.corners, ui.settings.glass, ui.light].join();
  if (body.dataset.look !== undefined && body.dataset.look !== look) restyle(doc);
  body.dataset.look = look;
  body.dataset.accent = ui.settings.accent;
  body.dataset.density = ui.settings.density;
  body.dataset.corners = ui.settings.corners;
  body.classList.toggle("no-glass", !ui.settings.glass);
}

/** How long a change of look moves things to their new size and colour, in ms; matches
 * `body.restyling` in styles/appearance.css. */
const RESTYLE_MS = 260;
const restyling = new WeakMap<Document, ReturnType<typeof setTimeout>>();

/** Lets what a change of look or theme resizes or recolours move there instead of
 * jumping, for the length of the change only: transitions on every element would cost
 * a style pass on every change the rest of the time. */
function restyle(doc: Document) {
  doc.body.classList.add("restyling");
  clearTimeout(restyling.get(doc));
  restyling.set(
    doc,
    setTimeout(() => doc.body.classList.remove("restyling"), RESTYLE_MS + 60),
  );
}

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
