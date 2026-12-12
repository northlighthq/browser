// State shared by the sidebar's modules: the browser state pushed by the browser
// process and tabs collapsing before they close.

import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import type { Piece } from "../bindings/Piece";
import type { UiState } from "../bindings/UiState";
import { send } from "./bridge";
import { MOTION } from "./motion";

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
  sidebarPeek: false,
  sidebarNarrowing: null,
  arrangement: null,
  safeMode: false,
  replacements: true,
  prompt: null,
  warning: null,
  webauthn: null,
  clearNotice: null,
  update: null,
  updateStale: null,
  installOffer: null,
  restartUpdate: null,
  programLink: null,
  light: false,
  theme: { id: "builtin.default", properties: [], density: "regular", glass: true },
  suggestions: [],
  keyword: null,
  workspaces: [],
  groups: [],
  settings: {
    search: "duck_duck_go",
    customEngines: [],
    remoteSuggestions: false,
    addressColours: true,
    caretBrowsing: false,
    caretBrowsingAsk: true,
    vimMode: false,
    landingMotion: "on_mains",
    followSystem: false,
    followSystemContrast: true,
    systemContrast: false,
    adBlocking: true,
    // Replaced by the browser's first state; these are the defaults of `privacy::Choices`.
    privacy: {
      gpc: true,
      do_not_track: false,
      block_third_party_cookies: true,
      webrtc: "public_interface_only",
      components: { crl_set: false, pki_metadata: false, hyphenation: false, widevine: false },
      spellcheck: false,
      strip_tracking: true,
      strip_campaign: true,
    },
    blockedPermissions: [],
    // The defaults of `scam::Choices`.
    scam: { password_reuse: true, clipboard_commands: true, lookalikes: true, dialog_floods: true, disguised_downloads: true },
    // The defaults of `sponsorblock::Choices`: off.
    sponsorblock: {
      enabled: false,
      categories: {
        sponsor: "skip",
        selfpromo: "button",
        exclusive_access: "bar",
        interaction: "button",
        intro: "bar",
        outro: "bar",
        preview: "bar",
        hook: "bar",
        filler: "bar",
        music_offtopic: "bar",
        poi_highlight: "button",
      },
      min_duration: 0,
    },
    sponsorblockStats: { skipped: 0, saved: 0 },
    // Until the browser's first state: no check runs in a build without a release key.
    updates: {
      available: false,
      enabled: true,
      off: null,
      host: null,
      version: "",
      channel: "",
      kind: null,
      newest: null,
      checked: null,
      error: null,
    },
    // Replaced by the browser's first state: nothing applied, nothing known.
    components: {
      patched: false,
      refused: null,
      startedWith: { crl_set: false, pki_metadata: false, hyphenation: false, widevine: false },
      widevine: "unknown",
      widevineReason: null,
    },
    installation: {
      managed: false,
      mode: null,
      installedVersion: null,
      checked: null,
      error: null,
      newest: null,
      updateAvailable: false,
      packageManager: null,
      canInstall: false,
      busy: null,
      result: null,
      failed: false,
    },
    filters: {
      lists: [],
      updating: false,
      error: null,
      scriptlets: { enabled: false, version: null, commit: null, downloading: false, error: null, updatesOff: null },
    },
    downloadDir: "",
    customDownloadDir: false,
    folderProblem: null,
    memoryBudgetMb: null,
    addressBar: "sidebar",
    sidebarSide: "left",
    newTabPosition: "bottom",
    linkTabs: "in_group",
    programLinks: "ask",
    programLinksPerMinute: 10,
    fileChooser: "menu",
    dockSide: "right",
    accent: "theme",
    density: "normal",
    corners: "normal",
    glass: true,
  },
  settingsOpen: false,
  onboarding: false,
  defaults: null,
  themes: null,
  chromium: null,
  externalSchemes: null,
  backups: null,
  sync: null,
  dockOpen: false,
  activeWorkspace: 0,
  split: null,
  selection: [],
  containers: [],
  notices: [],
  noticeOrder: [],
  plugins: [],
  pluginNotices: [],
  shortcuts: [],
  gestures: [],
  recording: null,
  shortcutNotice: null,
  vimKeys: [],
  vimNotice: null,
  shield: { blocked: 0, applies: false, allowed: false },
  pagePlugins: 0,
  menu: null,
  card: null,
  pluginWidgets: { widgets: [], library: [], modal: null },
  passwords: { available: false, created: false, keyrings: [], autoLockMinutes: 15, logins: null, review: [], message: null },
  restoreOffer: null,
  sessionRestore: { mode: "every_start", saved: false, problem: null, leftOut: 0, unclean: false, offer: null, crashLoop: null },
  lockedSaves: null,
  pluginsWaiting: [],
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
/** The layout in use puts `piece` in `region` (the arrangement the browser pushes). */
export const placed = (region: "topBar" | "sidebar", piece: Piece) => ui.arrangement?.[region].pieces.includes(piece) ?? false;

/** The sidebar is on the right of the pages, as the layout in use arranges it. */
export const sidebarRight = () => ui.arrangement?.sidebarSide === "right";

export const [favicons, setFavicons] = createStore<Record<number, string>>({});

/** The favicon of tab `id`, if it has one the UI shows. */
export const faviconOf = (id: number): string | undefined => {
  const favicon = favicons[id];
  return favicon?.startsWith(FAVICON_PREFIX) ? favicon : undefined;
};

/** The theme's custom properties each document's body holds, to remove those a new look leaves out. */
const themed = new WeakMap<Document, Set<string>>();

/**
 * Gives `doc`'s body the theme's look: its tokens as custom properties, set through the
 * CSSOM (the page's Content-Security-Policy forbids inline styles, not this), and its
 * density, radii and glass as attributes (styles/appearance.css). The first time, the
 * colours are set without a fade; later changes cross-fade (styles/tokens.css).
 */
export function applyLook(doc: Document) {
  const body = doc.body;
  const theme = ui.theme;
  const before = themed.get(doc);
  const now = new Set<string>();
  for (const [name, value] of theme.properties) {
    body.style.setProperty(name, value);
    now.add(name);
  }
  for (const name of before ?? []) if (!now.has(name)) body.style.removeProperty(name);
  themed.set(doc, now);
  body.dataset.density = theme.density;
  body.dataset.glass = theme.glass ? "on" : "off";
  for (const size of ["s", "m", "l"]) body.toggleAttribute(`data-radius-${size}`, now.has(`--radius-${size}`));
  if (!before && theme.properties.length > 0) {
    // After the first look has been drawn, so it does not fade in from the built-in one.
    doc.defaultView?.requestAnimationFrame(() => body.classList.add("fade"));
  }
}

/** How long a closing tab collapses before it is closed, in ms; matches styles/tabs.css. */
const TAB_CLOSE_MS = MOTION.exit;

/**
 * How long a collapsed row waits for the browser to close its tab, in ms, before it
 * comes back: a tab the browser did not close (without asking anything) is shown again.
 */
const TAB_CLOSE_WAIT_MS = 5000;

// Tabs collapsing before they close. The browser closes them after the animation; a row
// stays collapsed until the state no longer lists its tab (`settleClosing`), so it is
// never drawn again between the command and the state that answers it.
export const [closing, setClosing] = createSignal<ReadonlySet<number>>(new Set());

/** Tabs the close command was sent for, and whether a question of theirs was waiting then. */
const asked = new Map<number, boolean>();

const forget = (ids: readonly number[]) => {
  for (const id of ids) asked.delete(id);
  setClosing((s) => {
    if (!ids.some((id) => s.has(id))) return s;
    const next = new Set(s);
    for (const id of ids) next.delete(id);
    return next;
  });
};

/**
 * Lets go of the collapsed rows whose tabs the state no longer lists, and of those
 * whose page asks something since the command was sent ("Leave this page?" from
 * `beforeunload`): the tab stays until it is answered, so its row comes back. Called
 * after each state.
 */
export function settleClosing() {
  const tabs = new Map(ui.tabs.map((t) => [t.id, t]));
  forget(
    [...closing()].filter((id) => {
      const tab = tabs.get(id);
      return !tab || (tab.waiting && asked.get(id) === false);
    }),
  );
}

export function closeTab(id: number) {
  closeTabs([id]);
}

/**
 * Closes tabs `ids` together: their rows collapse at once, then one command closes them
 * all, so the browser shows a tab that stays instead of each of them in turn.
 */
export function closeTabs(ids: number[]) {
  const fresh = ids.filter((id) => !closing().has(id));
  if (fresh.length === 0) return;
  setClosing((s) => new Set([...s, ...fresh]));
  setTimeout(() => {
    for (const id of fresh) asked.set(id, ui.tabs.find((t) => t.id === id)?.waiting ?? false);
    send(fresh.length === 1 ? { cmd: "close_tab", id: fresh[0] ?? null } : { cmd: "close_tabs", ids: fresh });
    setTimeout(() => forget(fresh), TAB_CLOSE_WAIT_MS);
  }, TAB_CLOSE_MS);
}
