// Search: DuckDuckGo's results page in the browser's look (ADR 0068), against the
// stand-in for DuckDuckGo that the HTTPS fixture serves under its hosts
// (lib/ddg-fixture.mjs); the real DuckDuckGo is never asked.
//
// Order: runs in the active tab, after the navigation checks; it sets the default engine
// to Search and puts DuckDuckGo back as the default when it ends. Needs openssl, like the
// other HTTPS checks (see fixtures.mjs).

import { certProblem, secure } from "../lib/fixtures.mjs";
import { ddgLog, RESULTS_DELAY_MS } from "../lib/ddg-fixture.mjs";
import { check, command, shownTarget, sleep, uiState, waitFor } from "../lib/harness.mjs";

const RESULTS_PAGE = "https://html.duckduckgo.com/html/";

/** The results page shown in the active tab, once its address is the results page's. */
const resultsTab = (query) =>
  shownTarget("the results page", (t) => t.type === "page" && t.url.startsWith(RESULTS_PAGE) && t.url.includes(encodeURIComponent(query).replace(/%20/g, "+")));

export const searchSkin = check("Search shows DuckDuckGo's own page in the browser's look", async () => {
  if (!secure) throw new Error(certProblem || "no HTTPS fixture");
  await command({ cmd: "set_search_engine", engine: "search" });
  await waitFor("Search is the default", async () => (await uiState()).settings.search === "search");
  // Nothing is asked before the user searches.
  const before = ddgLog.length;
  await sleep(1000);
  if (ddgLog.length !== before) throw new Error(`DuckDuckGo was asked before any search: ${JSON.stringify(ddgLog.slice(before))}`);
  try {
    await command({ cmd: "navigate", input: "rust skin check" });
    const tab = await resultsTab("rust skin check");
    try {
      // The address bar shows DuckDuckGo's own address.
      const st = await uiState();
      const shown = st.tabs.find((t) => t.id === st.active)?.url ?? "";
      if (!shown.startsWith(`${RESULTS_PAGE}?`)) throw new Error(`the address shown is ${shown}`);
      // While the results are still on their way, the page already has the theme's
      // ground: the stylesheet was in place before anything was drawn.
      const early = await tab.eval(`({ ground: getComputedStyle(document.documentElement).backgroundColor,
        results: !!document.querySelector(".serp__results"), loading: document.readyState })`);
      if (early.loading === "loading" && early.results) throw new Error("the results arrived before the check could look");
      if (early.ground === "rgb(255, 255, 255)" || early.ground === "rgba(0, 0, 0, 0)") throw new Error(`the page was drawn in its own colours first: ${JSON.stringify(early)}`);
      // Then the results are revealed and the skeleton is gone.
      await waitFor("results revealed", () => tab.eval(`document.documentElement.classList.contains("nl-skin")
        && document.documentElement.classList.contains("nl-revealed") && !document.querySelector(".nl-skeleton")`), RESULTS_DELAY_MS + 8000)
        .catch(async (e) => {
          const state = await tab.eval(`({ root: document.documentElement.className, skeleton: !!document.querySelector(".nl-skeleton"),
            ready: document.readyState, results: document.querySelectorAll("#links > .result").length })`);
          throw new Error(`${e.message}: ${JSON.stringify(state)}`);
        });
      const laid = await tab.eval(`(() => { const r = document.querySelector("#links > .result").getBoundingClientRect();
        return { left: Math.round(r.left), ground: getComputedStyle(document.body).backgroundColor, opacity: getComputedStyle(document.querySelector(".serp__results")).opacity }; })()`);
      if (laid.left !== 56 || laid.opacity !== "1") throw new Error(`results not in the skin's column: ${JSON.stringify(laid)}`);
      // The skin lives in its own world: the page's scripts cannot reach it.
      const reach = await tab.eval(`typeof globalThis.__nlSearchReveal + typeof globalThis.__nlSkinPainted`);
      if (reach !== "undefinedundefined") throw new Error(`the page's world sees the skin: ${reach}`);
      // The keyboard moves a highlight over the results.
      await tab.eval(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }))`);
      const active = await tab.eval(`[...document.querySelectorAll("#links > .result")].findIndex((r) => r.classList.contains("nl-active"))`);
      if (active !== 1) throw new Error(`the second result is not highlighted: ${active}`);
      // The next page is DuckDuckGo's own form, and gets the skin too.
      const posts = ddgLog.length;
      await tab.eval(`document.querySelector(".nav-link .btn").click()`);
      await waitFor("the next page asked", () => ddgLog.slice(posts).some((r) => r.method === "POST" && r.form.s === "10"));
      await waitFor("next page revealed", () => tab.eval(`document.title.endsWith("at DuckDuckGo") && !!document.querySelector("#links > .result")
        && document.querySelector(".result__a").textContent.includes("(page 2)") && document.documentElement.classList.contains("nl-revealed")`), RESULTS_DELAY_MS + 8000);
    } finally {
      tab.close();
    }
    // A page whose markup the skin does not know keeps DuckDuckGo's own look.
    await command({ cmd: "navigate", input: "changed markup" });
    const plain = await resultsTab("changed markup");
    try {
      await waitFor("the plain page", () => plain.eval(`document.readyState === "complete" && !!document.querySelector(".answer")`), 8000);
      await sleep(300);
      const look = await plain.eval(`({ skin: document.documentElement.className, ground: getComputedStyle(document.body).backgroundColor,
        opacity: getComputedStyle(document.querySelector(".answers")).opacity })`);
      if (look.skin !== "" || look.ground !== "rgb(255, 255, 255)" || look.opacity !== "1") throw new Error(`the changed page is not DuckDuckGo's own: ${JSON.stringify(look)}`);
    } finally {
      plain.close();
    }
  } finally {
    await command({ cmd: "set_search_engine", engine: "duck_duck_go" });
  }
});
