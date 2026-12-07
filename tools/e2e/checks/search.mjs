// Search: address-bar suggestions from history, what the address bar refuses to open,
// custom search engines and remote suggestions.
//
// Order: "address-bar suggestions come from this session's pages" needs the find page
// visited by the navigation checks. The last three checks are a sequence:
// "custom search engines" adds the HTTPS fixture engine (kept in `fixtureEngine`) and
// makes it the default, "search suggestions" asks it and expects no request to it
// before, and "removing the default search engine" removes it. They need openssl (see
// fixtures.mjs).

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { origin, server, secure, certProblem, suggestLog } from "../lib/fixtures.mjs";
import { sleep, profile, stderr, waitFor, check, ui, uiState, command, activeTitle, noticeMatching, dismissNotices } from "../lib/harness.mjs";

export const historySuggestions = check("address-bar suggestions come from this session's pages", async () => {
  await command({ cmd: "suggest", input: "fixture find" });
  const found = await waitFor("suggestion", async () => (await uiState()).suggestions.find((s) => s.url === `${origin}/find.html`));
  if (found.title !== "Fixture Find") throw new Error(`unexpected suggestion ${JSON.stringify(found)}`);
  // Shown in the sidebar, the list floats over the tabs instead of pushing them down.
  const listTop = () => ui.eval(`document.querySelector(".list").getBoundingClientRect().top`);
  const top = await listTop();
  await command({ cmd: "focus_address_bar" });
  await waitFor("address bar focused", async () => (await ui.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
  await ui.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = "fixture find";
    i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
  await waitFor("suggestions shown", async () => (await ui.eval("document.querySelectorAll('.suggestion').length")) > 0);
  if ((await listTop()) !== top) throw new Error(`the tab list moved from ${top} to ${await listTop()}`);
  const covered = await ui.eval(`(() => { const s = document.querySelector(".suggestions").getBoundingClientRect();
    const e = document.elementFromPoint(s.left + s.width / 2, s.bottom - 4); return !!e?.closest(".suggestions"); })()`);
  if (!covered) throw new Error("the suggestions are drawn under the tab list");
  await ui.eval(`document.querySelector(".omnibox input").blur()`);
  await command({ cmd: "suggest", input: "" });
  await waitFor("no suggestions", async () => (await uiState()).suggestions.length === 0);
});

export const javascriptIsSearched = check("javascript: in the address bar becomes a search", async () => {
  await command({ cmd: "navigate", input: "javascript:alert(1)" });
  await waitFor("search url", async () => (await uiState()).url.includes("duckduckgo.com/?q=javascript"));
});

export const credentialsNotOpened = check("credentials typed in the address bar are neither opened nor searched", async () => {
  // A local page, whose address nothing changes behind the test's back.
  const before = `${origin}/one.html?credentials`;
  await command({ cmd: "navigate", input: before });
  await waitFor("on the local page", async () => (await uiState()).url === before);
  for (const input of ["user:hunter2@127.0.0.1", `http://user:hunter2@127.0.0.1:${server.address().port}/one.html`]) {
    const answer = await command({ cmd: "navigate", input });
    if (!String(answer).startsWith("ok")) throw new Error(`navigate answered ${answer}`);
    const notice = await waitFor("notice", () => noticeMatching("user name or password"));
    const leaked = (await uiState()).notices.find((n) => n.text.includes("hunter2"));
    if (leaked) throw new Error(`notice: ${leaked.text}`);
    await sleep(300);
    if ((await uiState()).url !== before) throw new Error(`went to ${(await uiState()).url}`);
    await command({ cmd: "dismiss_notice", id: notice.id });
    await waitFor("notice dismissed", async () => (await noticeMatching("user name or password")) === null);
  }
  if (stderr.includes("hunter2")) throw new Error("the password reached the log");
});

let fixtureEngine = null;

export const customEngines = check("custom search engines are validated, saved and searched by keyword", async () => {
  if (!secure) throw new Error(certProblem);
  const file = join(profile, "settings.json");
  const engine = (fields) => command({ cmd: "save_search_engine", id: null, suggest_url: null, keyword: null, ...fields });
  for (const search_url of ["http://127.0.0.1/?q=%s", "javascript:alert(%s)", `${secure}/search?q=`, `${secure}/search?q=%s&r=%s`]) {
    const refused = await engine({ name: "Bad", search_url });
    if (!String(refused).startsWith("ERR 400")) throw new Error(`accepted ${search_url}: ${refused}`);
  }
  const added = await engine({ name: "Fixture", search_url: `${secure}/search?q=%s`, suggest_url: `${secure}/suggest?q=%s`, keyword: "fx" });
  if (added !== "ok") throw new Error(`not added: ${added}`);
  fixtureEngine = await waitFor("engine listed", async () => (await uiState()).settings.customEngines.find((e) => e.name === "Fixture"));
  const twin = await engine({ name: "Twin", search_url: `${secure}/search?q=%s`, keyword: "FX" });
  if (!String(twin).includes("keyword")) throw new Error(`duplicate keyword accepted: ${twin}`);
  await command({ cmd: "navigate", input: "fx hello world" });
  await waitFor("keyword search", async () => (await activeTitle()) === "Results: hello world");
  await command({ cmd: "set_search_engine", engine: { custom: fixtureEngine.id } });
  await command({ cmd: "navigate", input: "plain words" });
  await waitFor("default search", async () => (await activeTitle()) === "Results: plain words");
  await waitFor("engine saved", async () => {
    const saved = existsSync(file) && JSON.parse(readFileSync(file, "utf8"));
    return saved && saved.search?.custom === fixtureEngine.id && saved.custom_engines?.some((e) => e.keyword === "fx");
  });
});

export const remoteSuggestions = check("search suggestions are opt-in, cookieless, filtered and shown as searches", async () => {
  if (!secure || !fixtureEngine) throw new Error(certProblem || "no fixture engine");
  const suggest = (input) => command({ cmd: "suggest", input });
  const searches = async () => (await uiState()).suggestions.filter((s) => s.kind === "search");
  // Off by default: nothing leaves the browser.
  if ((await uiState()).settings.remoteSuggestions) throw new Error("on by default");
  await suggest("alpha");
  await sleep(800);
  if (suggestLog.length) throw new Error(`sent while off: ${suggestLog.map((l) => l.q)}`);

  await command({ cmd: "set_remote_suggestions", enabled: true });
  await waitFor("on", async () => (await uiState()).settings.remoteSuggestions);
  // Typed quickly: only the last input is sent.
  await ui.eval(`["g", "ga", "gam", "game"].forEach((input) => cefQuery({ request: JSON.stringify({ cmd: "suggest", input }),
    onSuccess() {}, onFailure() {} })); true`);
  const game = await waitFor("game suggestions", async () => {
    const found = await searches();
    return found.length === 2 && found;
  });
  if (game[0].title !== "game one" || game[0].url !== `${secure}/search?q=game+one`) throw new Error(`unexpected ${JSON.stringify(game)}`);
  if (suggestLog.map((l) => l.q).join() !== "game") throw new Error(`sent ${suggestLog.map((l) => l.q)}`);

  // The answer set a cookie; the next request must not carry it.
  await suggest("beta");
  await waitFor("beta suggestions", async () => (await searches())[0]?.title === "beta one");
  // Global Privacy Control is on by default, and the browser's own requests carry it
  // like the tabs' do.
  const allowed = ["accept", "accept-encoding", "accept-language", "connection", "host", "sec-fetch-dest", "sec-fetch-mode", "sec-fetch-site", "sec-gpc", "user-agent"];
  for (const { q, headers } of suggestLog) {
    const names = Object.keys(headers).sort();
    if (names.join() !== allowed.join()) throw new Error(`request for ${q} sent headers ${names}`);
    if (headers.accept !== "application/x-suggestions+json, application/json") throw new Error(`accept: ${headers.accept}`);
    if (headers["sec-gpc"] !== "1") throw new Error(`sec-gpc: ${headers["sec-gpc"]}`);
  }

  // Addresses, credentials, paths and numbers are never sent; neither is the keyword.
  const before = suggestLog.length;
  for (const input of ["user:hunter2@example.org", "https://example.org/?token=1", "EXAMPLE.org/private",
    "alice@example.org", "/etc/passwd", "4111 1111 1111 1111", "password=hunter2", "fx example.org", "x".repeat(81)]) {
    await suggest(input);
  }
  await sleep(800);
  if (suggestLog.length !== before) throw new Error(`sent ${suggestLog.slice(before).map((l) => l.q)}`);
  await suggest("fx keyword query");
  await waitFor("keyword suggestions", async () => (await searches())[0]?.title === "keyword query one");
  if (suggestLog.at(-1).q !== "keyword query") throw new Error(`sent ${suggestLog.at(-1).q}`);

  // Nothing typed in a private tab is sent, although suggestions are on and the same
  // input is sent from a normal tab.
  const normalTab = (await uiState()).active;
  await command({ cmd: "new_private_tab" });
  const privateTab = await waitFor("a private tab for suggestions", async () => {
    const s = await uiState();
    const t = s.tabs.find((x) => x.id === s.active);
    return t?.session.kind === "private" && t;
  });
  const sentBefore = suggestLog.length;
  for (const input of ["puppies", "fx puppies"]) await suggest(input);
  await sleep(800);
  if (suggestLog.length !== sentBefore) throw new Error(`sent from a private tab: ${suggestLog.slice(sentBefore).map((l) => l.q)}`);
  if ((await searches()).length) throw new Error("search suggestions shown in a private tab");
  await command({ cmd: "close_tab", id: privateTab.id });
  await waitFor("private tab closed", async () => !(await uiState()).tabs.some((t) => t.id === privateTab.id));
  await command({ cmd: "activate", id: normalTab, focus: true });
  await suggest("puppies");
  await waitFor("sent from the normal tab", async () => suggestLog.at(-1)?.q === "puppies");

  // Oversized and malformed answers show nothing.
  for (const input of ["huge", "broken"]) {
    await suggest(input);
    await waitFor(`request for ${input}`, async () => suggestLog.some((l) => l.q === input));
    await sleep(400);
    if ((await searches()).length) throw new Error(`${input} answer shown`);
  }

  // Suggestions are cleaned and shown as text.
  await ui.send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await ui.eval(`(() => { const a = document.querySelector(".omnibox input"); a.focus(); a.value = "hostile";
    a.dispatchEvent(new InputEvent("input", { bubbles: true })); return true; })()`);
  const shown = await waitFor("hostile suggestions shown", async () => {
    const titles = await ui.eval(`[...document.querySelectorAll(".suggestion.search .suggestion-title")].map((e) => e.textContent)`);
    return titles.length === 3 && titles;
  });
  if (shown.join("|") !== "evil|<img src=x onerror=alert(1)>|fine one") throw new Error(`shown ${JSON.stringify(shown)}`);
  if (await ui.eval(`document.querySelectorAll(".suggestions img").length`)) throw new Error("markup was interpreted");
  await ui.eval(`document.querySelector(".omnibox input").blur(); true`);
  await ui.send("Emulation.setFocusEmulationEnabled", { enabled: false });

  // Turned off again: nothing is sent.
  await command({ cmd: "set_remote_suggestions", enabled: false });
  const sent = suggestLog.length;
  await suggest("delta");
  await sleep(800);
  if (suggestLog.length !== sent) throw new Error("sent after turning suggestions off");
  await suggest("");
});

export const defaultEngineRemoved = check("removing the default search engine falls back to the built-in one", async () => {
  if (!fixtureEngine) throw new Error(certProblem || "no fixture engine");
  await command({ cmd: "remove_search_engine", id: fixtureEngine.id });
  await waitFor("removed", async () => {
    const s = await uiState();
    return s.settings.customEngines.length === 0 && s.settings.search === "duck_duck_go";
  });
});
