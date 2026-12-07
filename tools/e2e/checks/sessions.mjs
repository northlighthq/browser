// Sessions: private tabs and groups, containers, and blocking in both.
//
// Order: "containers keep separate cookies" expects no container but the seeded "Bank"
// (7) and the two it makes, so "menus open links in the page's session" must delete
// the one it made. Its first container is kept in `work` for "a workspace can open its
// new tabs in a container", "a container's downloads" (which puts its download folder
// back) and "deleting a container". The private token these checks
// load is what shutdown.mjs searches the profile for after exit. "a tab of a private
// group moved to another window" opens a window and a private group and closes both;
// the drag check opens and closes its tabs and a container of its own. Both show the
// tab shown before again.

import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin, privateToken, lockedKeyring, containerToken } from "../lib/fixtures.mjs";
import { sleep, profile, targets, waitFor, Session, check, ui, uiState, command, noticeMatching, dismissNotices, downloads, Skipped } from "../lib/harness.mjs";
import { answerWith, startFakePortal } from "../lib/portal.mjs";
import { centerOf, rightClick } from "../lib/input.mjs";
import { openMenu, chooseItem } from "../lib/surface.mjs";
import { uiTargets, newWindowUi, stateOf, closeWindow } from "./windows.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

// Sessions. Cookie jars are read through /echo titles in the UI state, which works
// whatever DevTools lists for other request contexts.
const tabWith = (st, part) => st.tabs.find((t) => t.url.includes(part));

const echoed = (part) => waitFor(`echo ${part}`, async () => {
  const title = tabWith(await uiState(), part)?.title;
  return title?.startsWith("echo ") && title;
});

const activeTab = async () => { const s = await uiState(); return s.tabs.find((t) => t.id === s.active); };

const closeAndWait = async (id) => {
  await command({ cmd: "close_tab", id });
  await waitFor(`tab ${id} closed`, async () => !(await uiState()).tabs.some((t) => t.id === id));
};

export const privateTabCookies = check("a private tab keeps its cookies from other tabs, and they end with its session", async () => {
  await command({ cmd: "open_tab", url: `${origin}/set-cookie?normal=1` });
  await waitFor("normal cookie", async () => tabWith(await uiState(), "set-cookie?normal=1")?.title === "set normal=1");
  await command({ cmd: "new_private_tab" });
  const priv = await waitFor("private tab active", async () => { const t = await activeTab(); return t?.session.kind === "private" && t; });
  await command({ cmd: "navigate", input: `${origin}/set-cookie?secret=${privateToken}` });
  await waitFor("private cookie", async () => (await activeTab())?.title === `set secret=${privateToken}`);
  await command({ cmd: "navigate", input: `${origin}/echo?private` });
  const inside = await echoed("echo?private");
  if (inside !== `echo private: secret=${privateToken}`) throw new Error(`the private tab sees ${inside}`);
  // Web storage, IndexedDB, the Cache API and the HTTP cache, searched for after exit.
  await command({ cmd: "navigate", input: `${origin}/store.html?${privateToken}` });
  await waitFor("private storage written", async () => {
    const title = (await activeTab())?.title ?? "";
    if (title.startsWith("store failed")) throw new Error(title);
    return title === `stored ${privateToken}`;
  });
  await waitFor("private glyph where the close button is", () =>
    ui.eval(`!!document.querySelector('.tab[data-id="${priv.id}"] .private-close .incognito')`));
  // The browser refuses to bookmark a private page even when asked directly, by the
  // ribbon's command, Ctrl+D's or a drop on a bookmark folder's.
  await command({ cmd: "toggle_bookmark", id: priv.id });
  await command({ cmd: "bookmark_card", id: priv.id });
  await command({ cmd: "bookmark_tab", id: priv.id, folder: null });
  await sleep(300);
  if (await ui.eval(`!!document.querySelector(".bookmark-sheet")`)) throw new Error("the bookmark card opened for a private page");
  if ((await uiState()).tabs.find((t) => t.id === priv.id)?.bookmarked) throw new Error("a private page was bookmarked");
  await command({ cmd: "open_tab", url: `${origin}/echo?normal` });
  const outside = await echoed("echo?normal");
  if (outside !== "echo normal: normal=1") throw new Error(`a normal tab sees ${outside}`);
  if (await ui.eval(`!!document.querySelector('.tab[data-id="${(await activeTab()).id}"] .private-close')`)) {
    throw new Error("a normal tab shows the private glyph");
  }
  // Private pages leave no suggestions, and closing the tab leaves nothing to reopen.
  await command({ cmd: "suggest", input: privateToken });
  await sleep(300);
  if ((await uiState()).suggestions.length) throw new Error("a private page is suggested");
  await command({ cmd: "suggest", input: "" });
  await closeAndWait(priv.id);
  const before = new Set((await uiState()).tabs.map((t) => t.id));
  await command({ cmd: "reopen_closed_tab" });
  await sleep(500);
  for (const t of (await uiState()).tabs.filter((t) => !before.has(t.id))) {
    if (t.url.includes("echo?private") || t.session.kind !== "default") throw new Error(`reopened ${t.url}`);
    await closeAndWait(t.id);
  }
  // A new private session starts empty: the closed one's cookie is gone.
  await command({ cmd: "new_private_tab" });
  await waitFor("second private tab", async () => (await activeTab())?.session.kind === "private");
  await command({ cmd: "navigate", input: `${origin}/echo?fresh` });
  const fresh = await echoed("echo?fresh");
  if (fresh.trim() !== "echo fresh:") throw new Error(`a new private session sees ${fresh}`);
  await closeAndWait((await activeTab()).id);
});

export const privateGroup = check("a private group shares one session that other tabs do not see", async () => {
  await command({ cmd: "new_private_group" });
  const first = await waitFor("private group tab", async () => {
    const t = await activeTab();
    return t?.session.kind === "private" && t.group !== null && t;
  });
  const group = (await uiState()).groups.find((g) => g.id === first.group);
  if (group?.private !== first.session.id) throw new Error(`group ${JSON.stringify(group)} for ${JSON.stringify(first.session)}`);
  await waitFor("glyph in the group header", () =>
    ui.eval(`!!document.querySelector('.group-header[data-group="${group.id}"] .group-glyph')`));
  await command({ cmd: "navigate", input: `${origin}/set-cookie?grp=1` });
  await waitFor("group cookie", async () => (await activeTab())?.title === "set grp=1");
  await command({ cmd: "new_tab_in_group", group: group.id });
  const second = await waitFor("second group tab", async () => { const t = await activeTab(); return t?.id !== first.id && t; });
  if (second.group !== group.id || second.session.id !== first.session.id) throw new Error(`joined as ${JSON.stringify(second)}`);
  await command({ cmd: "navigate", input: `${origin}/echo?group` });
  const shared = await echoed("echo?group");
  if (shared !== "echo group: grp=1") throw new Error(`the group's second tab sees ${shared}`);
  // A page opened from the group stays in its session and group.
  const page = await waitFor("group tab target", async () => (await targets()).find((t) => t.url.includes("/echo?group")));
  const s = new Session(page.webSocketDebuggerUrl);
  await s.eval(`window.open("${origin}/echo?popup"); true`, true);
  s.close();
  const popupTitle = await echoed("echo?popup");
  const popup = tabWith(await uiState(), "echo?popup");
  if (popupTitle !== "echo popup: grp=1" || popup.session.id !== first.session.id || popup.group !== group.id) {
    throw new Error(`popup ${JSON.stringify(popup)}`);
  }
  // A tab of another session cannot join the group.
  const normal = (await uiState()).tabs.find((t) => t.session.kind === "default" && !t.pinned);
  await command({ cmd: "move_tab", id: normal.id, before: null, workspace: null, group: group.id });
  await sleep(300);
  if ((await uiState()).tabs.find((t) => t.id === normal.id)?.group === group.id) {
    throw new Error("a normal tab joined a private group");
  }
  // A standalone private tab is a session of its own.
  await command({ cmd: "new_private_tab" });
  await waitFor("standalone private tab", async () => { const t = await activeTab(); return t?.session.kind === "private" && t.group === null; });
  await command({ cmd: "navigate", input: `${origin}/echo?alone` });
  const alone = await echoed("echo?alone");
  if (alone.trim() !== "echo alone:") throw new Error(`a standalone private tab sees ${alone}`);
  await closeAndWait((await activeTab()).id);
  await command({ cmd: "close_group", id: group.id });
  await waitFor("group closed", async () => !(await uiState()).groups.some((g) => g.id === group.id));
});

export const privateGroupTabToWindow = check("a tab of a private group moved to another window arrives in a private group of the same session", async () => {
  const start = (await uiState()).active;
  await command({ cmd: "new_private_group" });
  const first = await waitFor("private group tab", async () => {
    const t = await activeTab();
    return t?.session.kind === "private" && t.group !== null && t;
  });
  await command({ cmd: "new_tab_in_group", group: first.group });
  const second = await waitFor("second group tab", async () => {
    const t = await activeTab();
    return t?.id !== first.id && t?.group === first.group && t;
  });
  const before = await uiTargets();
  await command({ cmd: "move_tabs_to_new_window", ids: [second.id], screen: null });
  const win = await newWindowUi(before);
  try {
    const st = await waitFor("the tab in the new window", async () => {
      const s = await stateOf(win.session);
      return s.tabs.some((t) => t.id === second.id) && s;
    });
    const moved = st.tabs.find((t) => t.id === second.id);
    if (moved.session.kind !== "private" || moved.session.id !== first.session.id) throw new Error(`the moved tab is in ${JSON.stringify(moved.session)}`);
    // Still sharing the group's session, it says so with a private group's header.
    const group = st.groups.find((g) => g.id === moved.group);
    if (!group || group.private !== first.session.id) throw new Error(`the moved tab arrived in group ${JSON.stringify(group ?? moved.group)}`);
    if (group.id === first.group) throw new Error("the moved tab is still in the first window's group");
    await waitFor("glyph in its group header", () =>
      win.session.eval(`!!document.querySelector('.group-header[data-group="${group.id}"] .group-glyph')`));
  } finally {
    await closeWindow(win);
  }
  await command({ cmd: "close_group", id: first.group });
  await waitFor("group closed", async () => !(await uiState()).groups.some((g) => g.id === first.group));
  await command({ cmd: "activate", id: start, focus: true });
  await waitFor("the tab shown before", async () => (await uiState()).active === start);
});

export const linkMenusKeepSession = check("menus open links in the page's session, a private tab or a container", async () => {
  // Each page has its own fragment, so its DevTools target is told apart from others.
  const privateUrl = `${origin}/menu.html#private`;
  const boxUrl = `${origin}/menu.html#container`;
  const linkTabs = async () => (await uiState()).tabs.filter((t) => t.url === `${origin}/two.html`);
  // Right-clicks the link of the menu page at `url` and chooses `label` in its menu.
  const openLinkWith = async (url, label) => {
    const target = await waitFor(`target of ${url}`, async () => (await targets()).find((x) => x.url === url));
    const page = new Session(target.webSocketDebuggerUrl);
    try {
      await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
      const before = new Set((await linkTabs()).map((t) => t.id));
      await rightClick(page, await centerOf(page, "#l"));
      await chooseItem(await openMenu("link"), label);
      return await waitFor(`link opened with "${label}"`, async () => (await linkTabs()).find((t) => !before.has(t.id)));
    } finally {
      page.close();
    }
  };
  await command({ cmd: "new_private_tab" });
  const priv = await waitFor("private tab", async () => { const t = await activeTab(); return t?.session.kind === "private" && t; });
  await command({ cmd: "navigate", input: privateUrl });
  await waitFor("menu page in the private tab", async () => (await activeTab())?.url === privateUrl);
  const inside = await openLinkWith(privateUrl, "Open link in new tab");
  if (inside.session.kind !== "private" || inside.session.id !== priv.session.id) {
    throw new Error(`a link from a private tab opened in ${JSON.stringify(inside.session)}`);
  }
  await closeAndWait(inside.id);
  await command({ cmd: "activate", id: priv.id, focus: true });
  await waitFor("back on the private tab", async () => (await uiState()).active === priv.id);
  const fresh = await openLinkWith(privateUrl, "Open link in private tab");
  if (fresh.session.kind !== "private" || fresh.session.id === priv.session.id) {
    throw new Error(`"Open link in private tab" opened in ${JSON.stringify(fresh.session)}`);
  }
  await closeAndWait(fresh.id);
  await closeAndWait(priv.id);
  // From a normal page into a container, through the container submenu.
  const known = new Set((await uiState()).containers.map((c) => c.id));
  await command({ cmd: "new_container" });
  const box = await waitFor("a new container", async () => (await uiState()).containers.find((c) => !known.has(c.id)));
  await command({ cmd: "open_tab", url: boxUrl });
  await waitFor("menu page", async () => (await activeTab())?.url === boxUrl);
  const boxed = await openLinkWith(boxUrl, box.name);
  if (boxed.session.kind !== "container" || boxed.session.id !== box.id) {
    throw new Error(`the container entry opened in ${JSON.stringify(boxed.session)}`);
  }
  await closeAndWait(boxed.id);
  await closeAndWait(tabWith(await uiState(), boxUrl).id);
  await command({ cmd: "delete_container", id: box.id });
  await waitFor("container deleted", async () => !(await uiState()).containers.some((c) => c.id === box.id));
});

export const deletedContainerData = check("data of deleted containers is removed at start, other data is left", async () => {
  if (existsSync(join(profile, "container-99"))) throw new Error("container-99 is still there");
  if (!existsSync(join(profile, "container-42", "Cookies"))) throw new Error("container-42 was removed without a deletion");
  if (!existsSync(join(profile, "container-07"))) throw new Error("container-07 was removed");
  // The old layout: emptied, its data moved, and gone.
  if (readFileSync(join(profile, "container-41", "Cookies"), "utf8") !== "cookies of a container kept in the old place") {
    throw new Error("the data of containers/41 did not move to container-41");
  }
  if (existsSync(join(profile, "containers"))) throw new Error("the old containers directory is still there");
  const bank = (await uiState()).containers.find((c) => c.id === 7);
  if (bank?.keyring !== lockedKeyring) throw new Error(`protected container ${JSON.stringify(bank)}`);
});

let work;
// A plain container left with a lasting cookie, for the check after a restart.
let kept;

export const containerCookies = check("containers keep separate cookies, reopen in place and are kept in the profile", async () => {
  await command({ cmd: "new_container" });
  await command({ cmd: "new_container" });
  const [a, b] = await waitFor("two containers", async () => {
    const c = (await uiState()).containers.filter((c) => c.id !== 7);
    return c.length === 2 && c;
  });
  if (a.id <= 7 || b.id <= a.id) throw new Error(`ids ${a.id}, ${b.id} reuse an earlier one`);
  work = a;
  await command({ cmd: "rename_container", id: a.id, name: "  Work\n" });
  await waitFor("renamed", async () => (await uiState()).containers.find((c) => c.id === a.id)?.name === "Work");
  await command({ cmd: "new_container_tab", container: a.id });
  const tab = await waitFor("container tab", async () => { const t = await activeTab(); return t?.session.kind === "container" && t.session.id === a.id && t; });
  await command({ cmd: "navigate", input: `${origin}/set-cookie?work=1` });
  await waitFor("container cookie", async () => (await activeTab())?.title === "set work=1");
  await command({ cmd: "navigate", input: `${origin}/echo?worka` });
  const inside = await echoed("echo?worka");
  if (inside !== "echo worka: work=1") throw new Error(`the container tab sees ${inside}`);
  await waitFor("container colour on the tab", () =>
    ui.eval(`!!document.querySelector('.tab[data-id="${tab.id}"] .container-mark[data-color="${a.color}"]')`));
  await command({ cmd: "new_container_tab", container: b.id });
  await waitFor("second container tab", async () => (await activeTab())?.session.id === b.id);
  await command({ cmd: "navigate", input: `${origin}/echo?workb` });
  const other = await echoed("echo?workb");
  if (other.trim() !== "echo workb:") throw new Error(`another container sees ${other}`);
  // A lasting cookie (session cookies are never kept), read again after a restart.
  await command({ cmd: "navigate", input: `${origin}/set-cookie?keep=${containerToken};Max-Age=86400` });
  await waitFor("lasting container cookie", async () => (await activeTab())?.title?.startsWith(`set keep=${containerToken}`));
  kept = b;
  await command({ cmd: "open_tab", url: `${origin}/echo?plain` });
  const plain = await echoed("echo?plain");
  if (plain.includes("work=1")) throw new Error(`the default session sees ${plain}`);
  // A closed container tab reopens in its container.
  await closeAndWait(tab.id);
  await command({ cmd: "reopen_closed_tab" });
  const back = await waitFor("reopened", async () => tabWith(await uiState(), "echo?worka"));
  if (back.session.kind !== "container" || back.session.id !== a.id) throw new Error(`reopened in ${JSON.stringify(back.session)}`);
  const saved = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));
  const names = saved.containers?.map((c) => `${c.id}:${c.name}:${c.keyring ?? ""}`).sort();
  const expected = [`${a.id}:Work:`, `${b.id}:${b.name}:`, `7:Bank:${lockedKeyring}`].sort();
  if (JSON.stringify(names) !== JSON.stringify(expected)) throw new Error(`settings.json containers ${JSON.stringify(saved.containers)}`);
  if (!existsSync(join(profile, `container-${a.id}`))) throw new Error("no data directory for the container");
  for (const t of (await uiState()).tabs.filter((t) => /echo\?(worka|workb|plain)/.test(t.url))) await closeAndWait(t.id);
});

export const workspaceContainer = check("a workspace can open its new tabs in a container, never a locked one", async () => {
  if (!work) throw new Error("needs the container from the previous check");
  const ws = (await uiState()).activeWorkspace;
  const bound = async () => (await uiState()).workspaces.find((w) => w.id === ws).container;
  await command({ cmd: "set_workspace_container", id: ws, container: work.id });
  await waitFor("bound", async () => (await bound()) === work.id);
  await command({ cmd: "new_tab" });
  const t = await waitFor("new tab in the container", async () => { const t = await activeTab(); return t?.session.kind === "container" && t; });
  if (t.session.id !== work.id) throw new Error(`opened in ${JSON.stringify(t.session)}`);
  await closeAndWait(t.id);
  await command({ cmd: "set_workspace_container", id: ws, container: 7 });
  await sleep(300);
  if ((await bound()) !== work.id) throw new Error("bound to a locked container");
  await command({ cmd: "set_workspace_container", id: ws, container: null });
  await waitFor("unbound", async () => (await bound()) === null);
});

export const protectedContainerRefused = check("a protected container is not opened, and the UI says why", async () => {
  const before = (await uiState()).tabs.length;
  await command({ cmd: "new_container_tab", container: 7 });
  // Its keyring is not in the profile (the fixture names a made-up id), so nothing can
  // open it.
  const notice = await waitFor("notice", () => noticeMatching("Bank"));
  if (!notice.text.includes("keyring")) throw new Error(`notice: ${notice.text}`);
  await waitFor("notice shown", () => ui.eval(`!!document.querySelector('.notice.browser-notice')`));
  if ((await uiState()).tabs.length !== before) throw new Error("a tab was opened");
  if (existsSync(join(profile, "container-7"))) throw new Error("the locked container got a directory");
  await command({ cmd: "dismiss_notice", id: notice.id });
  await waitFor("notice dismissed", async () => (await noticeMatching("Bank")) === null);
});

export const containerDownloads = check("a container's downloads go to the folder chosen for it; other tabs and private tabs keep the browser's, and a protected container says its files are not encrypted", async () => {
  if (!work) throw new Error("needs the container from the earlier check");
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-container-dl-"));
  const answers = join(dir, "answer.json");
  const own = join(dir, "work files");
  mkdirSync(own);
  const folderOf = async (id) => (await uiState()).containers.find((c) => c.id === id)?.download_dir ?? null;
  /** Downloads `name` in a new tab of `open` (a command) and closes it; returns the file's folder. */
  const download = async (open, name) => {
    const before = (await uiState()).active;
    await command(open);
    await waitFor("the new tab", async () => (await uiState()).active !== before);
    await command({ cmd: "navigate", input: `${origin}/attachment?name=${encodeURIComponent(name)}` });
    await waitFor(`${name} downloaded`, async () => (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
    await closeAndWait((await activeTab()).id);
    if (existsSync(join(own, name))) return own;
    if (existsSync(join(downloads, name))) return downloads;
    throw new Error(`${name} is in neither folder`);
  };
  let fake = null;
  try {
    await command({ cmd: "set_settings_open", open: true });
    await openSettingsPage("containers");
    await waitFor("the containers' folder rows", () => ui.eval(`!!document.querySelector('.container-setting .folder-choose')`));
    // Protected: the folder's note says its files are not encrypted.
    const bank = await ui.eval(`[...document.querySelectorAll(".container-setting")].find((e) => e.textContent.includes("Bank"))?.innerText ?? ""`);
    if (!bank.includes("Downloaded files are not encrypted")) throw new Error(`the protected container says: ${bank}`);
    try {
      fake = await startFakePortal(answers);
    } catch (e) {
      if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    }
    if (fake) {
      // Chosen in the system's folder chooser, starting in the browser's folder.
      answerWith(answers, { response: 0, uris: [`file://${own.split("/").map(encodeURIComponent).join("/")}`] });
      const asked = fake.requests.length;
      await ui.eval(`[...document.querySelectorAll(".container-setting")].find((e) => e.textContent.includes("Work")).querySelector(".folder-choose").click(), true`);
      const request = await waitFor("the chooser asked", () => fake.requests.length > asked && fake.requests[fake.requests.length - 1]);
      if (request.options.directory !== true || request.title !== "Choose where downloads of Work are saved" || request.options.current_folder !== downloads) {
        throw new Error(`the folder was asked as ${JSON.stringify(request)}`);
      }
    } else {
      await command({ cmd: "set_container_download_dir", id: work.id, path: own });
    }
    await waitFor("the container's folder set", async () => (await folderOf(work.id)) === own);
    await waitFor("kept in the profile", () =>
      JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).containers.find((c) => c.id === work.id)?.download_dir === own);
    // A folder inside the profile is refused, and the container keeps its own.
    await command({ cmd: "set_container_download_dir", id: work.id, path: join(profile, "inside") });
    const problem = await waitFor("the refusal", async () => (await uiState()).settings.folderProblem);
    if (problem.container !== work.id || !problem.message.includes("profile")) throw new Error(`the refusal: ${JSON.stringify(problem)}`);
    if ((await folderOf(work.id)) !== own) throw new Error("a refused folder replaced the container's");
    await command({ cmd: "set_settings_open", open: false });

    if ((await download({ cmd: "new_container_tab", container: work.id }, "container-work.txt")) !== own) throw new Error("the container's download is not in its folder");
    if ((await download({ cmd: "new_tab" }, "container-default.txt")) !== downloads) throw new Error("a default tab's download went to the container's folder");
    if ((await download({ cmd: "new_private_tab" }, "container-private.txt")) !== downloads) throw new Error("a private tab's download went to the container's folder");

    // Back to the browser's folder.
    await command({ cmd: "set_container_download_dir", id: work.id, path: null });
    await waitFor("the browser's folder again", async () => (await folderOf(work.id)) === null && !(await uiState()).settings.folderProblem);
    if ((await download({ cmd: "new_container_tab", container: work.id }, "container-again.txt")) !== downloads) throw new Error("the container's download did not go back to the browser's folder");
    if (!fake && !process.env.BROWSER_E2E_PORTAL) throw new Skipped("the folder chooser was not tried: no fake portal; BROWSER_E2E_PORTAL=1 makes this a failure");
  } finally {
    fake?.stop();
    await command({ cmd: "set_container_download_dir", id: work.id, path: null });
    await command({ cmd: "set_settings_open", open: false });
    rmSync(dir, { recursive: true, force: true });
  }
});

// A pop-up window (`shell::popup_windows`) downloads as its opener tab would: into the
// opener's container's folder, the browser's otherwise, listed in the downloads sheet.
// Relies on `work` from "containers keep separate cookies"; puts its folder back and
// closes every tab and pop-up it opens.
export const popupDownloads = check("a pop-up window's downloads are saved like its opener tab's: a container's folder, the browser's otherwise", async () => {
  if (!work) throw new Error("needs the container from the earlier check");
  const own = mkdtempSync(join(tmpdir(), "browser-e2e-popup-dl-"));
  /** Opens a tab with `open` (a command), downloads `name` from a pop-up of its page, closes both; returns the file's folder. */
  const download = async (open, name) => {
    const before = (await uiState()).active;
    await command(open);
    await waitFor("the new tab", async () => (await uiState()).active !== before);
    const page = `${origin}/two.html?popup-download-${encodeURIComponent(name)}`;
    await command({ cmd: "navigate", input: page });
    const target = await waitFor("the opener's page", async () => (await targets()).find((t) => t.url === page));
    const opener = new Session(target.webSocketDebuggerUrl);
    const popupUrl = `${origin}/one.html?popup-of-${encodeURIComponent(name)}`;
    try {
      await waitFor("the opener loaded", () => opener.eval("document.readyState === 'complete'"));
      // A pop-up needs a user gesture (Blink opens nothing without one).
      await opener.eval(`window.dlPop = window.open(${JSON.stringify(popupUrl)}, "dl", "width=420,height=420"); true`, true);
      const popup = await waitFor("the pop-up's page", async () => (await targets()).find((t) => t.url === popupUrl));
      const p = new Session(popup.webSocketDebuggerUrl);
      try {
        await waitFor("the pop-up loaded", () => p.eval("document.readyState === 'complete'"));
        await p.eval(`location.href = ${JSON.stringify(`/attachment?name=${encodeURIComponent(name)}`)}; true`);
        await waitFor(`${name} downloaded from the pop-up`, async () => (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
      } finally {
        p.close();
      }
      await opener.eval("window.dlPop.close(); true");
      await waitFor("the pop-up closed", async () => !(await targets()).some((t) => t.url.startsWith(popupUrl)));
    } finally {
      opener.close();
      await closeAndWait((await activeTab()).id);
    }
    if (existsSync(join(own, name))) return own;
    if (existsSync(join(downloads, name))) return downloads;
    throw new Error(`${name} is in neither folder`);
  };
  try {
    await command({ cmd: "set_container_download_dir", id: work.id, path: own });
    await waitFor("the container's folder set", async () => (await uiState()).containers.find((c) => c.id === work.id)?.download_dir === own);
    if ((await download({ cmd: "new_container_tab", container: work.id }, "popup-work.txt")) !== own) throw new Error("a container's pop-up did not download into its folder");
    if ((await download({ cmd: "new_tab" }, "popup-default.txt")) !== downloads) throw new Error("a default tab's pop-up did not download into the browser's folder");
    if ((await download({ cmd: "new_private_tab" }, "popup-private.txt")) !== downloads) throw new Error("a private tab's pop-up did not download into the browser's folder");
  } finally {
    await command({ cmd: "set_container_download_dir", id: work.id, path: null });
    rmSync(own, { recursive: true, force: true });
  }
});

export const deleteContainer = check("deleting a container closes its tabs and forgets it", async () => {
  if (!work) throw new Error("needs the container from the earlier check");
  await command({ cmd: "new_container_tab", container: work.id });
  await waitFor("container tab", async () => (await activeTab())?.session.id === work.id);
  await command({ cmd: "delete_container", id: work.id });
  await waitFor("gone with its tabs", async () => {
    const s = await uiState();
    return !s.containers.some((c) => c.id === work.id) && !s.tabs.some((t) => t.session.kind === "container" && t.session.id === work.id);
  });
  // Forgotten, and recorded as deleted: its data goes at the next start.
  await waitFor("forgotten on disk", () => {
    const saved = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));
    return !saved.containers.some((c) => c.id === work.id) && saved.deleted_containers.includes(work.id);
  });
  if (!existsSync(join(profile, `container-${work.id}`))) throw new Error("its data went before the next start");
});

export const shieldInSessions = check("ad blocking and cosmetic rules apply in private and container tabs", async () => {
  const probe = async (label) => {
    await command({ cmd: "navigate", input: `${origin}/probe.html` });
    let last;
    await waitFor(`${label} tab blocks`, async () => (last = (await activeTab())?.title) === "probe ad=blocked shown=none", 10000)
      .catch((e) => { throw new Error(`${e.message}; the ${label} tab shows ${last}`); });
  };
  await command({ cmd: "new_private_tab" });
  const priv = await waitFor("private tab", async () => { const t = await activeTab(); return t?.session.kind === "private" && t; });
  await probe("private");
  await closeAndWait(priv.id);
  const known = new Set((await uiState()).containers.map((c) => c.id));
  await command({ cmd: "new_container" });
  const box = await waitFor("a new container", async () => (await uiState()).containers.find((c) => !known.has(c.id)));
  await command({ cmd: "new_container_tab", container: box.id });
  await waitFor("container tab", async () => (await activeTab())?.session.id === box.id);
  await probe("container");
  await command({ cmd: "delete_container", id: box.id });
  await waitFor("container deleted", async () => !(await uiState()).containers.some((c) => c.id === box.id));
});

/**
 * What a drag of tab `id`'s row hands to whatever it is dropped on (another window's
 * page, another application): its text types, and whether it carries the sidebar's own
 * payload. A synthetic `dragstart` with a writable `DataTransfer` runs the row's own
 * handler; the `dragend` after it, inside the window, ends the drag as a cancel.
 */
const dragData = (id) => ui.eval(`(() => {
  const row = document.querySelector('.tab[data-id="${id}"]');
  if (!row) return null;
  const dt = new DataTransfer();
  row.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: dt, clientX: 10, clientY: 10 }));
  const out = { uris: dt.getData("text/uri-list"), text: dt.getData("text/plain"), tabs: dt.getData("application/x-northlight-tabs") !== "" };
  row.dispatchEvent(new DragEvent("dragend", { bubbles: true, dataTransfer: dt, screenX: screenX + 20, screenY: screenY + 20 }));
  return out; })()`);

export const dragsKeepSessionAddresses = check("dragging a private or container tab hands no address to where it is dropped; a default tab's address goes along", async () => {
  const start = (await uiState()).active;
  const dragOf = async (label, url) => {
    const tab = await waitFor(`${label} tab at its page`, async () => { const t = await activeTab(); return t?.url.startsWith(url) && t; });
    const data = await waitFor(`${label} row`, () => dragData(tab.id));
    if (!data.tabs) throw new Error(`the ${label} row's drag did not start: ${JSON.stringify(data)}`);
    return { tab, data };
  };
  const defaultUrl = `${origin}/one.html?drag-default`;
  await command({ cmd: "open_tab", url: defaultUrl });
  const plain = await dragOf("default", defaultUrl);
  // Wanted for default tabs (ADR 0002): text fields and other applications take them.
  if (plain.data.uris !== defaultUrl || plain.data.text !== defaultUrl) throw new Error(`a default tab's drag carries ${JSON.stringify(plain.data)}`);
  await closeAndWait(plain.tab.id);

  const privateUrl = `${origin}/one.html?drag-private`;
  await command({ cmd: "new_private_tab" });
  await waitFor("private tab", async () => (await activeTab())?.session.kind === "private");
  await command({ cmd: "navigate", input: privateUrl });
  const priv = await dragOf("private", privateUrl);
  if (priv.data.uris || priv.data.text) throw new Error(`a private tab's drag hands out ${JSON.stringify(priv.data)}`);
  await closeAndWait(priv.tab.id);

  const known = new Set((await uiState()).containers.map((c) => c.id));
  await command({ cmd: "new_container" });
  const box = await waitFor("a new container", async () => (await uiState()).containers.find((c) => !known.has(c.id)));
  try {
    const boxUrl = `${origin}/one.html?drag-container`;
    await command({ cmd: "new_container_tab", container: box.id });
    await waitFor("container tab", async () => (await activeTab())?.session.id === box.id);
    await command({ cmd: "navigate", input: boxUrl });
    const inBox = await dragOf("container", boxUrl);
    if (inBox.data.uris || inBox.data.text) throw new Error(`a container tab's drag hands out ${JSON.stringify(inBox.data)}`);
  } finally {
    await command({ cmd: "delete_container", id: box.id });
    await waitFor("container deleted", async () => !(await uiState()).containers.some((c) => c.id === box.id));
  }
  // Closing the active tab showed a neighbour: the tab shown before comes back.
  await command({ cmd: "activate", id: start, focus: true });
  await waitFor("the tab shown before", async () => (await uiState()).active === start);
});

// After shutdown.restart: the browser runs again on the same profile.
export const containerCookiesAfterRestart = check("a plain container's lasting cookies are there again after a restart", async () => {
  if (!kept) throw new Error("needs the container from \"containers keep separate cookies\"");
  if (!(await uiState()).containers.some((c) => c.id === kept.id)) throw new Error("the container was not kept");
  await command({ cmd: "new_container_tab", container: kept.id });
  await waitFor("container tab", async () => (await activeTab())?.session.id === kept.id);
  await command({ cmd: "navigate", input: `${origin}/echo?restarted` });
  const seen = await echoed("echo?restarted");
  if (!seen.includes(`keep=${containerToken}`)) throw new Error(`after a restart the container sees "${seen}"`);
  await command({ cmd: "open_tab", url: `${origin}/echo?restarteddefault` });
  const plain = await echoed("echo?restarteddefault");
  if (plain.includes(containerToken)) throw new Error(`the default session sees ${plain}`);
});
