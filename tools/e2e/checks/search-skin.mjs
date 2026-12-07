// Search: DuckDuckGo's results page in the browser's look (ADR 0068), against the
// stand-in for DuckDuckGo that the HTTPS fixture serves under its hosts
// (lib/ddg-fixture.mjs); the real DuckDuckGo is never asked.
//
// Order: runs in the active tab, after the navigation checks; it sets the default engine
// to Search and puts DuckDuckGo back as the default when it ends, with the active tab
// off Search's results (so no later check runs beside the sources card). Needs openssl, like the
// other HTTPS checks (see fixtures.mjs).

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { certProblem, secure } from "../lib/fixtures.mjs";
import { ddgLog, RESULTS_DELAY_MS } from "../lib/ddg-fixture.mjs";
import { allTargets, check, command, display, Session, shownTarget, Skipped, sleep, uiState, waitFor } from "../lib/harness.mjs";
import { SLOWEST_SOURCE_MS, sourcesLog } from "../lib/sources-fixture.mjs";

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
    // After a theme change, the next search is drawn in the new theme.
    const light = (await uiState()).light;
    const lightness = (rgb) => rgb.match(/\d+/g).slice(0, 3).reduce((a, v) => a + Number(v), 0) / 3;
    const first = await (async () => {
      await command({ cmd: "navigate", input: "theme before" });
      const t = await resultsTab("theme before");
      try {
        await waitFor("revealed", () => t.eval(`document.documentElement.classList.contains("nl-revealed")`), RESULTS_DELAY_MS + 8000);
        return lightness(await t.eval(`getComputedStyle(document.body).backgroundColor`));
      } finally {
        t.close();
      }
    })();
    await command({ cmd: "set_theme", light: !light });
    try {
      await command({ cmd: "navigate", input: "theme after" });
      const t = await resultsTab("theme after");
      try {
        await waitFor("revealed", () => t.eval(`document.documentElement.classList.contains("nl-revealed")`), RESULTS_DELAY_MS + 8000);
        const after = lightness(await t.eval(`getComputedStyle(document.body).backgroundColor`));
        if (light ? after >= first : after <= first) throw new Error(`the page kept the old theme: lightness ${first} then ${after}`);
      } finally {
        t.close();
      }
    } finally {
      await command({ cmd: "set_theme", light });
    }
  } finally {
    await leaveSearch();
  }
});

/** Puts DuckDuckGo back as the default and takes the active tab off Search's results,
 * so that no later check runs beside the sources card. */
async function leaveSearch() {
  await command({ cmd: "set_search_engine", engine: "duck_duck_go" });
  await command({ cmd: "navigate", input: `${secure}/` });
  await waitFor("the active tab off Search's results", async () => {
    const st = await uiState();
    return !(st.tabs.find((t) => t.id === st.active)?.url ?? "").startsWith(RESULTS_PAGE);
  });
}

/** A DevTools session for the document of Search's sources card (layout/searchcard.tsx). */
const cardDocument = () =>
  waitFor("the sources card's window", async () => {
    const target = (await allTargets()).find((t) => t.title === "Sources" && t.url === "about:blank");
    return target ? new Session(target.webSocketDebuggerUrl) : null;
  });

export const searchCard = check("Search's sources card fills beside the results and leaves with them", async () => {
  if (!secure) throw new Error(certProblem || "no HTTPS fixture");
  await command({ cmd: "set_search_engine", engine: "search" });
  try {
    const card = await cardDocument();
    try {
      // Nothing is asked before the user searches.
      const before = sourcesLog.length;
      await sleep(1000);
      if (sourcesLog.length !== before) throw new Error(`a source was asked before any search: ${JSON.stringify(sourcesLog.slice(before))}`);
      await command({ cmd: "navigate", input: "rust card check" });
      const page = await resultsTab("rust card check");
      try {
        // The card comes at once, a skeleton per source, and fills as they answer.
        await waitFor("the card of the search", () => card.eval(`document.querySelector(".sc-query")?.textContent === "rust card check"`));
        const loading = await card.eval(`document.querySelectorAll('.sc-source[data-state="loading"]').length`);
        if (loading === 0) throw new Error("no source showed a skeleton while the slowest was still on its way");
        await waitFor("every source answered", () => card.eval(`document.querySelectorAll('.sc-source[data-state="done"]').length === 5`), SLOWEST_SOURCE_MS + 8000);
        const shown = await card.eval(`[...document.querySelectorAll(".sc-source")].map((s) => ({
          name: s.querySelector(".sc-name").textContent,
          links: [...s.querySelectorAll(".sc-link")].map((a) => a.href),
          facts: [...s.querySelectorAll(".sc-facts")].map((f) => f.textContent),
          credit: s.querySelector(".sc-credit")?.textContent ?? "" }))`);
        const names = shown.map((s) => s.name).join(", ");
        if (names !== "Wikipedia, Wikidata, Stack Overflow, GitHub, Hacker News") throw new Error(`the sources shown: ${names}`);
        const [wikipedia, , stack, github, news] = shown;
        if (!/^https:\/\/[a-z]{2,3}\.wikipedia\.org\/wiki\/Rust_\(programming_language\)$/.test(wikipedia.links[0] ?? "")) throw new Error(`Wikipedia's first item: ${wikipedia.links[0]}`);
        if (!stack.facts[0]?.includes("by Ana & Bo, CC BY-SA 4.0")) throw new Error(`Stack Overflow's item names no author and licence: ${stack.facts[0]}`);
        if (github.links[0] !== "https://github.com/rust-lang/rust" || !github.facts[0]?.includes("104k stars")) throw new Error(`GitHub's first item: ${JSON.stringify(github)}`);
        if (!news.facts[0]?.includes("Discussion")) throw new Error(`Hacker News' story has no discussion link: ${news.facts[0]}`);
        const uncredited = shown.filter((s) => !s.credit.startsWith("From "));
        if (uncredited.length) throw new Error(`sources without their credit line: ${uncredited.map((s) => s.name)}`);
        // Each source was asked once, about the query.
        const asked = sourcesLog.slice(before);
        if (asked.length !== 5 || !asked.every((r) => r.query.includes("rust+card+check"))) throw new Error(`the sources were asked: ${JSON.stringify(asked)}`);
        // The card stands beside the page at its width.
        const widths = { card: await card.eval("innerWidth"), page: await page.eval("innerWidth") };
        if (widths.card !== 320) throw new Error(`the card is ${widths.card} wide`);
        // An item opens in the tab, and the card leaves with the results.
        await card.eval(`document.querySelector(".sc-link").dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }))`);
        await waitFor("the article opened in the tab", async () => {
          const st = await uiState();
          return /^https:\/\/[a-z]{2,3}\.wikipedia\.org\/wiki\/Rust_/.test(st.tabs.find((t) => t.id === st.active)?.url ?? "");
        });
        await waitFor("the card gone", () => card.eval(`!document.querySelector(".search-card")`));
        const article = await shownTarget("the article", (t) => t.type === "page" && t.url.includes(".wikipedia.org/wiki/"));
        try {
          await waitFor("the page area whole again", async () => (await article.eval("innerWidth")) > widths.page + 300);
        } finally {
          article.close();
        }
        // Back on the results, the card shows again with what the sources answered.
        await command({ cmd: "back" });
        await waitFor("the card back with the results", () => card.eval(`document.querySelectorAll('.sc-source[data-state="done"]').length === 5
          && document.querySelector(".sc-query").textContent === "rust card check"`));
        // A source that cannot answer says why; the others still answer.
        await command({ cmd: "navigate", input: "source failure check" });
        await waitFor("GitHub's failure shown", () => card.eval(`[...document.querySelectorAll(".sc-source")].some((s) =>
          s.querySelector(".sc-name").textContent === "GitHub" && s.dataset.state === "failed" && s.textContent.includes("too many searches"))
          && document.querySelectorAll('.sc-source[data-state="done"]').length === 4`), SLOWEST_SOURCE_MS + 8000);
      } finally {
        page.close();
      }
    } finally {
      card.close();
    }
  } finally {
    await leaveSearch();
  }
});

/**
 * With BROWSER_E2E_RECORD=<directory>: records the display while Search runs, in the
 * dark and the light theme, as PNG frames (`<dir>/<theme>/NNNN.png`, 30 per second, the
 * whole display, never a clipped page snapshot) and a timeline (`<dir>/<theme>.json`)
 * of each frame's page area: how many distinct colours a grid of samples has (1 is a
 * blank frame) and how many samples changed since the frame before. Skipped without it,
 * or on the shared desktop, which it never records.
 */
export const searchRecording = check("Search's veil and reveal are recorded frame by frame", async () => {
  const out = process.env.BROWSER_E2E_RECORD;
  if (!out) throw new Skipped("BROWSER_E2E_RECORD is not set");
  if (!display) throw new Skipped("no display of the test's own to record");
  if (!secure) throw new Error(certProblem || "no HTTPS fixture");
  const light = (await uiState()).light;
  await command({ cmd: "set_search_engine", engine: "search" });
  try {
    for (const theme of ["dark", "light"]) {
      await command({ cmd: "set_theme", light: theme === "light" });
      // From a page that is not Search's, so the card comes in on camera.
      await command({ cmd: "navigate", input: `${secure}/` });
      await sleep(1200);
      const dir = join(out, theme);
      mkdirSync(dir, { recursive: true });
      const SIZE = [1400, 900];
      const FPS = 30;
      const SECONDS = 5;
      const raw = join(out, `${theme}.rgb`);
      const ffmpeg = spawn("ffmpeg", ["-loglevel", "error", "-y", "-f", "x11grab", "-framerate", String(FPS), "-video_size", SIZE.join("x"),
        "-i", display.env.DISPLAY, "-t", String(SECONDS), "-f", "rawvideo", "-pix_fmt", "rgb24", raw], { stdio: ["ignore", "ignore", "inherit"] });
      const recorded = new Promise((r) => ffmpeg.on("exit", r));
      const startedAt = Date.now();
      await sleep(400);
      const submitAt = Date.now() - startedAt;
      await command({ cmd: "navigate", input: `rust ${theme} frames` });
      await recorded;
      // The page area is right of the sidebar; samples on a 24 px grid.
      const frame = SIZE[0] * SIZE[1] * 3;
      const bytes = readFileSync(raw);
      const timeline = [];
      let previous = null;
      for (let i = 0; (i + 1) * frame <= bytes.length; i++) {
        const samples = [];
        for (let y = 60; y < SIZE[1] - 20; y += 24) {
          for (let x = 300; x < SIZE[0] - 20; x += 24) {
            const o = i * frame + (y * SIZE[0] + x) * 3;
            samples.push((bytes[o] << 16) | (bytes[o + 1] << 8) | bytes[o + 2]);
          }
        }
        const changed = previous ? samples.filter((v, j) => v !== previous[j]).length : 0;
        timeline.push({ frame: i, ms: Math.round((i * 1000) / FPS), colours: new Set(samples).size, changed });
        previous = samples;
      }
      // PNG frames for people to look at.
      execFileSync("ffmpeg", ["-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-video_size", SIZE.join("x"), "-framerate", String(FPS),
        "-i", raw, join(dir, "%04d.png")]);
      rmSync(raw);
      writeFileSync(join(out, `${theme}.json`), JSON.stringify({ fps: FPS, submitAtMs: submitAt, frames: timeline }, null, 1) + "\n");
      const blank = timeline.filter((f) => f.ms > submitAt && f.colours === 1);
      if (blank.length) throw new Error(`${theme}: ${blank.length} blank frame(s) after the search, first at ${blank[0].ms} ms`);
      await sleep(1500);
    }
  } finally {
    await command({ cmd: "set_theme", light });
    await leaveSearch();
  }
}, 120000);
