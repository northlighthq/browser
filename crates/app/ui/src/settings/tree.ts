// The shape of the settings, as plain data: the browser's sections (General,
// Appearance…) and their pages, the plugins' entries below a divider, which rows the
// sidebar shows, and where items and pages that moved went. Pure, without Solid or the
// DOM, so that `npm test` checks it (test/tree.test.ts); registry.ts and view.tsx use it.
//
// A section is a row of the sidebar that opens into its pages. A section whose only
// page has the section's id is a page itself (Search & address bar, Sync, a plugin
// without categories). Items are named `page/item`; page ids are unique across the
// settings and never contain `/`.

/** A row of the sidebar that opens into pages. */
export interface SectionInfo {
  id: string;
  title: string;
  /** Position among sections; plugins' sections come after the browser's. */
  order: number;
  /** A plugin's entry: drawn below the divider. */
  plugin: boolean;
}

/** One page of settings. */
export interface PageInfo {
  id: string;
  /** The id of its section. */
  section: string;
  title: string;
  /** Plugins only: the category heading it is listed under in its plugin's entry. */
  category?: string | undefined;
  /** Position within its section. */
  order: number;
}

/** The browser's own sections, in the sidebar's order. */
export const BROWSER_SECTIONS = [
  { id: "general", title: "General" },
  { id: "appearance", title: "Appearance" },
  { id: "search", title: "Search & address bar" },
  { id: "privacy-security", title: "Privacy & security" },
  { id: "keyboard", title: "Keyboard" },
  { id: "sync", title: "Sync" },
  { id: "import-backups", title: "Import & backups" },
  { id: "advanced", title: "Advanced" },
  { id: "manage-plugins", title: "Plugins" },
] as const;

export type BrowserSectionId = (typeof BROWSER_SECTIONS)[number]["id"];

/** The browser's own pages, by section, in order. Ids of pages that were categories
 * before sections existed are kept, so that links to them (the lock card's "Site
 * settings", notices, the browser's `settingsCategory` messages) still land. */
export const BROWSER_PAGES = [
  { id: "startup", section: "general", title: "Startup" },
  { id: "tabs", section: "general", title: "Tabs & memory" },
  { id: "downloads", section: "general", title: "Downloads & files" },
  { id: "themes", section: "appearance", title: "Themes" },
  { id: "layout", section: "appearance", title: "Layout" },
  { id: "new-tab-page", section: "appearance", title: "New tab page" },
  { id: "accessibility", section: "appearance", title: "Accessibility" },
  { id: "search", section: "search", title: "Search & address bar" },
  { id: "privacy", section: "privacy-security", title: "Privacy" },
  { id: "security", section: "privacy-security", title: "Security" },
  { id: "sites", section: "privacy-security", title: "Sites" },
  { id: "blocking", section: "privacy-security", title: "Ad blocking" },
  { id: "sponsorblock", section: "privacy-security", title: "SponsorBlock" },
  { id: "passwords", section: "privacy-security", title: "Passwords & keys" },
  { id: "containers", section: "privacy-security", title: "Containers" },
  { id: "shortcuts", section: "keyboard", title: "Shortcuts" },
  { id: "vim", section: "keyboard", title: "Vim mode" },
  { id: "sync", section: "sync", title: "Sync" },
  { id: "import", section: "import-backups", title: "Import" },
  { id: "backups", section: "import-backups", title: "Back up & restore" },
  { id: "snapshots", section: "import-backups", title: "Snapshots" },
  { id: "chromium", section: "advanced", title: "Chromium" },
  { id: "external-links", section: "advanced", title: "Links to other programs" },
  { id: "diagnostics", section: "advanced", title: "Diagnostics" },
  { id: "plugins", section: "manage-plugins", title: "Installed" },
  { id: "add-plugins", section: "manage-plugins", title: "Install" },
] as const satisfies readonly { id: string; section: BrowserSectionId; title: string }[];

export type BrowserPageId = (typeof BROWSER_PAGES)[number]["id"];

/** Built-in sections use orders below this; plugins' sections follow from it. */
export const PLUGIN_ORDER = 1000;

/** The browser's sections and pages as `SectionInfo` and `PageInfo`. */
export function browserLayout(): { sections: SectionInfo[]; pages: PageInfo[] } {
  return {
    sections: BROWSER_SECTIONS.map((s, i) => ({ id: s.id, title: s.title, order: i * 10, plugin: false })),
    pages: BROWSER_PAGES.map((p, i) => ({ id: p.id, section: p.section, title: p.title, order: i })),
  };
}

/**
 * Items that moved, by the key they had before. Other parts of the interface name
 * items by key (the first-run flow shows some of them), and a key that names nothing
 * shows nothing, so the old keys keep finding the items. A key here never names a live
 * item and a target is never itself a key here (test/tree.test.ts, and the end-to-end
 * check that reads the registered items).
 */
export const MOVED: Readonly<Record<string, string>> = {
  // General was one page; it became Startup, Tabs & memory, and Downloads & files.
  "general/restore-session": "startup/restore-session",
  "general/session-status": "startup/session-status",
  "general/waiting-tabs": "startup/waiting-tabs",
  "general/link-tabs": "tabs/link-tabs",
  "general/memory-budget": "tabs/memory-budget",
  "memory/memory-budget": "tabs/memory-budget",
  "general/download-dir": "downloads/download-dir",
  "general/scam-disguised-downloads": "downloads/scam-disguised-downloads",
  "general/file-chooser": "downloads/file-chooser",
  // Ad blocking and SponsorBlock were parts of Privacy.
  "privacy/ad-blocking": "blocking/ad-blocking",
  "privacy/scriptlets": "blocking/scriptlets",
  "privacy/scriptlets-status": "blocking/scriptlets-status",
  "privacy/sponsorblock": "sponsorblock/enabled",
  // Import & backups was one page.
  "backups/import": "import/import",
  "backups/backups": "backups/export",
  // Appearance was one page; it became Themes, Layout and Accessibility.
  "appearance/themes": "themes/themes",
  "appearance/theme": "themes/theme",
  "appearance/customize": "themes/customize",
  "appearance/accent": "themes/accent",
  "appearance/corners": "themes/corners",
  "appearance/glass": "themes/glass",
  "appearance/high-contrast": "accessibility/high-contrast",
  "appearance/density": "accessibility/density",
  "appearance/address-colours": "search/address-colours",
  "appearance/layout-preview": "layout/layout-preview",
  "appearance/sidebar-side": "layout/sidebar-side",
  "appearance/compact": "layout/compact",
  "appearance/address-bar": "layout/address-bar",
  "appearance/new-tab-position": "layout/new-tab-position",
  // Shortcuts held caret browsing and Vim mode.
  "shortcuts/caret-browsing": "accessibility/caret-browsing",
  "shortcuts/caret-browsing-ask": "accessibility/caret-browsing-ask",
  "shortcuts/vim-mode": "vim/vim-mode",
  "shortcuts/vim-reset": "vim/vim-reset",
};

/** Moved items named by a prefix of their keys: every Vim key of an action. */
export const MOVED_PREFIXES: Readonly<Record<string, string>> = {
  "shortcuts/vim-": "vim/vim-",
};

/** Pages that are gone, by their old id, and the page that took their place. */
export const MOVED_PAGES: Readonly<Record<string, string>> = {
  memory: "tabs",
};

/** The key `key` has now: itself, or where it moved. */
export function currentKey(key: string): string {
  const moved = MOVED[key];
  if (moved !== undefined) return moved;
  for (const [from, to] of Object.entries(MOVED_PREFIXES)) {
    if (key.startsWith(from)) return to + key.slice(from.length);
  }
  return key;
}

/** Splits `page/item` at its first `/`; null when there is none. */
export function splitKey(key: string): { page: string; item: string } | null {
  const at = key.indexOf("/");
  return at <= 0 || at === key.length - 1 ? null : { page: key.slice(0, at), item: key.slice(at + 1) };
}

/** Pages of `section`, in order. */
export function pagesOf(section: string, pages: readonly PageInfo[]): PageInfo[] {
  return pages.filter((p) => p.section === section).sort((a, b) => a.order - b.order);
}

/** Whether `section` is a page itself: its only page has its id. */
export function isLeaf(section: string, pages: readonly PageInfo[]): boolean {
  const own = pagesOf(section, pages);
  return own.length === 1 && own[0]?.id === section;
}

/**
 * The page `id` names: a page, the first page of a section, or the page that took
 * the place of a page that is gone. Undefined when it names nothing.
 */
export function resolvePage(id: string, sections: readonly SectionInfo[], pages: readonly PageInfo[]): string | undefined {
  if (pages.some((p) => p.id === id)) return id;
  if (sections.some((s) => s.id === id)) return pagesOf(id, pages)[0]?.id;
  const moved = MOVED_PAGES[id];
  return moved !== undefined && pages.some((p) => p.id === moved) ? moved : undefined;
}

/** The words of a search, lower-case. */
export const searchWords = (query: string): string[] => query.trim().toLowerCase().split(/\s+/).filter(Boolean);

/** Whether every word is found in `text` (lower-case), in any order. */
export const matchesAll = (words: readonly string[], text: string): boolean => words.every((w) => text.includes(w));

/** One row of the sidebar's tree. */
export type Row =
  | { kind: "section"; key: string; id: string; title: string; plugin: boolean; leaf: boolean; expanded: boolean; page: string | undefined; count: number | undefined }
  | { kind: "category"; key: string; section: string; title: string }
  | { kind: "page"; key: string; id: string; section: string; title: string; level: 2 | 3; count: number | undefined; last: boolean }
  | { kind: "divider"; key: string };

/**
 * The rows the sidebar shows, in order: the browser's sections, then a divider and the
 * plugins' sections (when there are any). A section shows its pages while expanded; a
 * plugin's pages after the first are listed under their category headings. The last
 * row of an open section is marked `last` (where its guide ends).
 *
 * With `found` (a search), only pages in it are shown, with their counts, and every
 * section with one of them is open whatever `expanded` says.
 */
export function treeRows(
  sections: readonly SectionInfo[],
  pages: readonly PageInfo[],
  expanded: ReadonlySet<string>,
  found: ReadonlyMap<string, number> | null,
): Row[] {
  const rows: Row[] = [];
  const ordered = [...sections].sort((a, b) => Number(a.plugin) - Number(b.plugin) || a.order - b.order);
  let divided = false;
  for (const s of ordered) {
    const own = pagesOf(s.id, pages).filter((p) => !found || found.has(p.id));
    if (own.length === 0) continue;
    if (s.plugin && !divided && rows.length > 0) {
      rows.push({ kind: "divider", key: "divider" });
      divided = true;
    }
    const leaf = isLeaf(s.id, pages);
    const total = found ? own.reduce((n, p) => n + (found.get(p.id) ?? 0), 0) : undefined;
    const open = !leaf && (found !== null || expanded.has(s.id));
    rows.push({ kind: "section", key: `s:${s.id}`, id: s.id, title: s.title, plugin: s.plugin, leaf, expanded: open, page: leaf ? s.id : undefined, count: total });
    if (!open) continue;
    let category: string | undefined;
    for (const [at, p] of own.entries()) {
      if (p.category !== undefined && p.category !== category) {
        category = p.category;
        rows.push({ kind: "category", key: `c:${s.id}:${category}`, section: s.id, title: category });
      }
      rows.push({
        kind: "page",
        key: `p:${p.id}`,
        id: p.id,
        section: s.id,
        title: p.title,
        level: p.category === undefined ? 2 : 3,
        count: found ? found.get(p.id) : undefined,
        last: at === own.length - 1,
      });
    }
  }
  return rows;
}

/**
 * The row that stands for page `id` in `rows`: its own row, or its section's row
 * while the section is closed. Undefined when neither is shown.
 */
export function rowOfPage(id: string | undefined, rows: readonly Row[], pages: readonly PageInfo[]): Row | undefined {
  if (id === undefined) return undefined;
  const own = rows.find((r) => (r.kind === "page" && r.id === id) || (r.kind === "section" && r.page === id));
  if (own) return own;
  const section = pages.find((p) => p.id === id)?.section;
  return rows.find((r) => r.kind === "section" && r.id === section);
}

/** Rows the keyboard stops at: sections and pages, not headings or the divider. */
export const focusable = (r: Row): r is Extract<Row, { kind: "section" | "page" }> => r.kind === "section" || r.kind === "page";
