// Tabs: the start tab, opening, switching, pinning, reordering, closing and reopening.
//
// Order: these checks count tabs. "first tab loads the start URL" runs first, on the one
// tab the browser starts with. "new tab opens next to the active tab" expects exactly
// one tab before it, and "switching tabs", "a tab can be pinned" and "tabs can be
// reordered" expect exactly the two tabs it leaves, in their original order and none
// pinned (the drag checks between them restore both). "closing the active tab selects a
// neighbour" expects the first tab to show Fixture Two (left by the navigation checks)
// and leaves one tab. "a closed tab can be reopened" expects no other tab at
// /one.html.

import { origin } from "../lib/fixtures.mjs";
import { sleep, targets, waitFor, Session, check, uiState, command, activeTitle } from "../lib/harness.mjs";

export const firstTabLoads = check("first tab loads the start URL", async () => {
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
});

export const newTabOpensNextToActive = check("new tab opens next to the active tab and becomes active", async () => {
  const before = await uiState();
  await command({ cmd: "new_tab" });
  // The tab is added and then activated; states pushed in between show it inactive.
  await waitFor("the new tab, active", async () => {
    const s = await uiState();
    return s.tabs.length === 2 && s.active !== before.active;
  });
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  await waitFor("title One in new tab", async () => (await activeTitle()) === "Fixture One");
});

export const switchingTabs = check("switching tabs", async () => {
  const s = await uiState();
  const other = s.tabs.find((t) => t.id !== s.active);
  await command({ cmd: "activate", id: other.id, focus: true });
  await waitFor("activation", async () => (await uiState()).active === other.id);
  await command({ cmd: "next_tab" });
  await waitFor("cycled", async () => (await uiState()).active === s.active);
});

export const pinAndUnpin = check("a tab can be pinned and unpinned", async () => {
  const id = (await uiState()).active;
  const pinned = (want) => async () => (await uiState()).tabs.find((t) => t.id === id)?.pinned === want;
  await command({ cmd: "set_pinned", id, pinned: true });
  await waitFor("pinned", pinned(true));
  await command({ cmd: "set_pinned", id, pinned: false });
  await waitFor("not pinned", pinned(false));
});

export const reorderPinnedFirst = check("tabs can be reordered and pinned tabs stay first", async () => {
  const ids = async () => (await uiState()).tabs.map((t) => t.id);
  const [a, b] = await ids();
  await command({ cmd: "move_tab", id: b, before: a, workspace: null, group: null });
  await waitFor("b before a", async () => (await ids()).join() === [b, a].join());
  await command({ cmd: "move_tab", id: b, before: null, workspace: null, group: null });
  await waitFor("b last", async () => (await ids()).join() === [a, b].join());
  // Pinning the last tab moves it to the front; it cannot be moved behind unpinned tabs.
  await command({ cmd: "set_pinned", id: b, pinned: true });
  await waitFor("pinned b first", async () => (await ids()).join() === [b, a].join());
  await command({ cmd: "move_tab", id: b, before: null, workspace: null, group: null });
  await sleep(300);
  if ((await ids()).join() !== [b, a].join()) throw new Error("a pinned tab moved behind an unpinned one");
  await command({ cmd: "set_pinned", id: b, pinned: false });
  await waitFor("b unpinned", async () => (await uiState()).tabs.every((t) => !t.pinned));
});

export const closeSelectsNeighbour = check("closing the active tab selects a neighbour", async () => {
  await command({ cmd: "close_tab", id: null });
  await waitFor("1 tab", async () => (await uiState()).tabs.length === 1);
  await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
});

export const newTabPage = check("new tabs show the new tab page with an empty address", async () => {
  const before = (await uiState()).tabs.length;
  await command({ cmd: "new_tab" });
  await waitFor("new tab page", async () => (await targets()).some((t) => t.title === "New tab"));
  const s = await uiState();
  if (s.tabs.length !== before + 1) throw new Error("no tab was added");
  if (s.url !== "about:blank") throw new Error(`address is ${s.url}`);
  // The photo comes from the browser itself (error_page::PHOTO_URL).
  const page = new Session((await targets()).find((t) => t.title === "New tab").webSocketDebuggerUrl);
  await waitFor("photo shown", () => page.eval("document.querySelector('.photo')?.complete && document.querySelector('.photo').naturalWidth > 0"));
  page.close();
  await command({ cmd: "close_tab", id: null });
  await waitFor("tab closed", async () => (await uiState()).tabs.length === before);
});

export const reopenClosedTab = check("a closed tab can be reopened", async () => {
  const url = `${origin}/one.html`;
  await command({ cmd: "open_tab", url });
  await waitFor("tab opened", async () => (await uiState()).tabs.some((t) => t.url === url));
  const id = (await uiState()).tabs.find((t) => t.url === url).id;
  await command({ cmd: "close_tab", id });
  await waitFor("tab closed", async () => !(await uiState()).tabs.some((t) => t.url === url));
  await command({ cmd: "reopen_closed_tab" });
  await waitFor("tab reopened", async () => (await uiState()).tabs.some((t) => t.url === url));
  await command({ cmd: "close_tab", id: (await uiState()).tabs.find((t) => t.url === url).id });
  await waitFor("reopened tab closed", async () => !(await uiState()).tabs.some((t) => t.url === url));
});
