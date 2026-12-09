// The settings' tree as data (src/settings/tree.ts): the browser's sections and pages,
// where moved items and pages went, which rows the sidebar shows and what a search
// opens. Run by `npm test` (and by `npm run build`) with Node's test runner.

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  BROWSER_PAGES,
  BROWSER_SECTIONS,
  MOVED,
  MOVED_PAGES,
  MOVED_PREFIXES,
  browserLayout,
  currentKey,
  isLeaf,
  resolvePage,
  rowOfPage,
  searchWords,
  matchesAll,
  splitKey,
  treeRows,
  type PageInfo,
  type SectionInfo,
} from "../src/settings/tree.ts";

const { sections, pages } = browserLayout();
const pageIds = new Set(pages.map((p) => p.id));

/** The categories the settings had before sections, and the pages they open now. */
const OLD_CATEGORIES: Record<string, string> = {
  appearance: "themes",
  general: "startup",
  search: "search",
  privacy: "privacy",
  sites: "sites",
  blocking: "blocking",
  sponsorblock: "sponsorblock",
  security: "security",
  passwords: "passwords",
  containers: "containers",
  shortcuts: "shortcuts",
  sync: "sync",
  backups: "backups",
  plugins: "plugins",
  chromium: "chromium",
  // Categories from before General gathered them.
  startup: "startup",
  downloads: "downloads",
  memory: "tabs",
  import: "import",
};

test("every page belongs to a section, and ids are unique and free of slashes", () => {
  const sectionIds = new Set(BROWSER_SECTIONS.map((s) => s.id));
  assert.equal(sectionIds.size, BROWSER_SECTIONS.length);
  assert.equal(pageIds.size, BROWSER_PAGES.length);
  for (const p of BROWSER_PAGES) {
    assert.ok(sectionIds.has(p.section), `${p.id} is in no section`);
    assert.ok(!p.id.includes("/"), p.id);
  }
  for (const s of BROWSER_SECTIONS) assert.ok(pages.some((p) => p.section === s.id), `${s.id} has no page`);
});

test("the approved order: General, Appearance, Search, Privacy & security, Keyboard, Sync, Import & backups, Advanced, Plugins", () => {
  assert.deepEqual(
    BROWSER_SECTIONS.map((s) => s.title),
    ["General", "Appearance", "Search & address bar", "Privacy & security", "Keyboard", "Sync", "Import & backups", "Advanced", "Plugins"],
  );
  const titles = (section: string) => pages.filter((p) => p.section === section).map((p) => p.title);
  assert.deepEqual(titles("appearance"), ["Themes", "Layout", "New tab page", "Accessibility"]);
  assert.deepEqual(titles("privacy-security"), ["Privacy", "Security", "Sites", "Ad blocking", "SponsorBlock", "Passwords & keys", "Containers"]);
  assert.deepEqual(titles("keyboard"), ["Shortcuts", "Vim mode"]);
  assert.deepEqual(titles("advanced"), ["Chromium", "Diagnostics", "Links to other programs"]);
});

test("every old category still opens a page, the one that holds what it held", () => {
  for (const [old, page] of Object.entries(OLD_CATEGORIES)) {
    assert.equal(resolvePage(old, sections, pages), page, old);
  }
  // Sections open their first page; plugin pages need their plugin.
  assert.equal(resolvePage("privacy-security", sections, pages), "privacy");
  assert.equal(resolvePage("plugin:org.example.gone", sections, pages), undefined);
  assert.equal(resolvePage("", sections, pages), undefined);
});

test("moved items go to live pages, never through another move, and no moved key is on a moved page", () => {
  for (const [from, to] of [...Object.entries(MOVED), ...Object.entries(MOVED_PREFIXES)]) {
    const target = splitKey(to.endsWith("-") ? `${to}x` : to);
    assert.ok(target, `${to} is not page/item`);
    assert.ok(pageIds.has(target.page), `${from} moved to ${to}, on no page`);
    assert.equal(MOVED[to], undefined, `${from} moves twice`);
    assert.ok(!Object.keys(MOVED_PREFIXES).some((p) => to.startsWith(p)), `${to} is moved again by a prefix`);
  }
  for (const [from, to] of Object.entries(MOVED_PAGES)) {
    assert.ok(!pageIds.has(from), `${from} is a live page`);
    assert.ok(pageIds.has(to), `${from} moved to ${to}, which is no page`);
  }
});

test("a key is resolved once: by its own entry, then by a prefix, else unchanged", () => {
  assert.equal(currentKey("general/restore-session"), "startup/restore-session");
  assert.equal(currentKey("startup/restore-session"), "startup/restore-session");
  assert.equal(currentKey("shortcuts/vim-scroll_down"), "vim/vim-scroll_down");
  assert.equal(currentKey("shortcuts/vim-mode"), "vim/vim-mode");
  assert.equal(currentKey("shortcuts/new_tab"), "shortcuts/new_tab");
  assert.equal(currentKey("plugin:a.b:c/key"), "plugin:a.b:c/key");
  assert.deepEqual(splitKey("plugin:a.b:c/key/x"), { page: "plugin:a.b:c", item: "key/x" });
  assert.equal(splitKey("nokey"), null);
  assert.equal(splitKey("/x"), null);
  assert.equal(splitKey("x/"), null);
});

// A small tree: one leaf section, one with two pages, a plugin without categories and
// one with an Overview and two categories.
const S: SectionInfo[] = [
  { id: "b", title: "B", order: 10, plugin: false },
  { id: "a", title: "A", order: 0, plugin: false },
  { id: "plugin:x", title: "X", order: 1001, plugin: true },
  { id: "plugin:w", title: "W", order: 1000, plugin: true },
];
const P: PageInfo[] = [
  { id: "a", section: "a", title: "A", order: 0 },
  { id: "b2", section: "b", title: "B two", order: 2 },
  { id: "b1", section: "b", title: "B one", order: 1 },
  { id: "plugin:w", section: "plugin:w", title: "W", order: 0 },
  { id: "plugin:x", section: "plugin:x", title: "Overview", order: 0 },
  { id: "plugin:x:p", section: "plugin:x", title: "P", category: "One", order: 1 },
  { id: "plugin:x:q", section: "plugin:x", title: "Q", category: "One", order: 2 },
  { id: "plugin:x:r", section: "plugin:x", title: "R", category: "Two", order: 3 },
];
const keys = (rows: ReturnType<typeof treeRows>) => rows.map((r) => r.key);

test("closed sections show one row each, the browser's before the divider and the plugins'", () => {
  assert.deepEqual(keys(treeRows(S, P, new Set(), null)), ["s:a", "s:b", "divider", "s:plugin:w", "s:plugin:x"]);
  assert.ok(isLeaf("a", P) && isLeaf("plugin:w", P));
  assert.ok(!isLeaf("b", P) && !isLeaf("plugin:x", P));
  // A leaf never opens.
  const leaf = treeRows(S, P, new Set(["a"]), null)[0];
  assert.ok(leaf?.kind === "section" && leaf.leaf && !leaf.expanded && leaf.page === "a");
});

test("an open section lists its pages in order; a plugin's categories head their pages", () => {
  const rows = treeRows(S, P, new Set(["b", "plugin:x"]), null);
  assert.deepEqual(keys(rows), [
    "s:a", "s:b", "p:b1", "p:b2", "divider", "s:plugin:w",
    "s:plugin:x", "p:plugin:x", "c:plugin:x:One", "p:plugin:x:p", "p:plugin:x:q", "c:plugin:x:Two", "p:plugin:x:r",
  ]);
  const levels = rows.flatMap((r) => (r.kind === "page" ? [`${r.id}:${r.level}`] : []));
  assert.deepEqual(levels, ["b1:2", "b2:2", "plugin:x:2", "plugin:x:p:3", "plugin:x:q:3", "plugin:x:r:3"]);
  // The guide along an open section's rows ends at its last page.
  const last = rows.flatMap((r) => (r.kind === "page" && r.last ? [r.id] : []));
  assert.deepEqual(last, ["b2", "plugin:x:r"]);
});

test("no divider without plugins, and none above plugins when nothing of the browser's is shown", () => {
  assert.deepEqual(keys(treeRows(S.slice(0, 2), P, new Set(), null)), ["s:a", "s:b"]);
  assert.deepEqual(keys(treeRows(S, P, new Set(), new Map([["plugin:x:r", 1]]))), ["s:plugin:x", "c:plugin:x:Two", "p:plugin:x:r"]);
});

test("a search shows only pages with results, opens their sections and counts them", () => {
  const rows = treeRows(S, P, new Set(), new Map([["b2", 3], ["a", 1], ["plugin:x:q", 2]]));
  assert.deepEqual(keys(rows), ["s:a", "s:b", "p:b2", "divider", "s:plugin:x", "c:plugin:x:One", "p:plugin:x:q"]);
  const counts = rows.map((r) => (r.kind === "section" || r.kind === "page" ? r.count : null));
  assert.deepEqual(counts, [1, 3, 3, null, 2, null, 2]);
  // The last page found in a section ends its guide, whatever is not shown after it.
  assert.deepEqual(rows.flatMap((r) => (r.kind === "page" && r.last ? [r.id] : [])), ["b2", "plugin:x:q"]);
  assert.deepEqual(keys(treeRows(S, P, new Set(), new Map())), []);
});

test("a page is shown by its own row, or by its section's while the section is closed", () => {
  const closed = treeRows(S, P, new Set(), null);
  assert.equal(rowOfPage("b2", closed, P)?.key, "s:b");
  assert.equal(rowOfPage("a", closed, P)?.key, "s:a");
  assert.equal(rowOfPage("plugin:x:r", closed, P)?.key, "s:plugin:x");
  const open = treeRows(S, P, new Set(["b"]), null);
  assert.equal(rowOfPage("b2", open, P)?.key, "p:b2");
  assert.equal(rowOfPage("gone", open, P), undefined);
  assert.equal(rowOfPage(undefined, open, P), undefined);
});

test("search words are found in any order, all of them", () => {
  assert.deepEqual(searchWords("  Block   THIRD "), ["block", "third"]);
  assert.ok(matchesAll(searchWords("third block"), "block third-party cookies"));
  assert.ok(!matchesAll(searchWords("third block zzz"), "block third-party cookies"));
  assert.ok(matchesAll([], "anything"));
});
