// The browser's look and motion on DuckDuckGo's HTML results page. Runs at document
// start in an isolated world of the tab (`shell::search_skin`), never in the page's
// main world. It reads nothing out of the page for anyone and sends nothing anywhere:
// its one message to the browser, through the world's binding, says that the styled
// page has painted, so the veil over the page area can go. The browser answers by
// calling `reveal` (below) in this world; without an answer the page reveals itself.
//
// When the page is not the one this script knows, it removes its stylesheet and the page
// keeps DuckDuckGo's own look.
//
// `sheetText`: the theme's tokens and skin.css; `binding`: the world's binding's name.
(function (sheetText, binding) {
  "use strict";
  const report = globalThis[binding];
  // Out of reach of anything else in this world.
  delete globalThis[binding];
  const SITE = "html.duckduckgo.com";
  if (location.hostname !== SITE || !/^\/html\/?$/.test(location.pathname)) return;

  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(sheetText);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  // The sheet hides the results until they are revealed: anything that fails from here
  // on takes the sheet away again, so the page is DuckDuckGo's own, never a hidden one.
  try {

  const SKELETON_ROWS = 6;
  // Entry of each result: a short rise and fade, one after the other.
  const STAGGER_MS = 40;
  const ENTER_MS = 320;
  // The theme's curve, read once the root element exists: at document start it does not.
  let ease = null;
  const EASE = () => (ease ??= getComputedStyle(document.documentElement).getPropertyValue("--nl-spring").trim() || "cubic-bezier(0.2, 0, 0, 1)");
  let revealed = false;
  let skeleton = null;

  function removeSkin() {
    document.adoptedStyleSheets = document.adoptedStyleSheets.filter((s) => s !== sheet);
    document.documentElement.classList.remove("nl-skin", "nl-revealed");
    skeleton?.remove();
  }

  // The markup this skin knows: the header's form and either results or DuckDuckGo's
  // "no results" text.
  function known() {
    return !!document.querySelector("#header .header__form .search__input")
      && !!document.querySelector(".serp__results #links.results")
      && (!!document.querySelector("#links .result .result__a") || !!document.querySelector(".no-results"));
  }

  function drawSkeleton() {
    skeleton = document.createElement("div");
    skeleton.className = "nl-skeleton";
    skeleton.setAttribute("aria-hidden", "true");
    for (let i = 0; i < SKELETON_ROWS; i++) {
      const row = document.createElement("div");
      row.className = "nl-skeleton-row";
      row.append(document.createElement("i"), document.createElement("i"), document.createElement("i"));
      skeleton.append(row);
    }
    document.body.append(skeleton);
  }

  // Shows the results: each one rises into place as its skeleton row fades.
  function reveal() {
    // A page left in DuckDuckGo's own look has nothing to reveal.
    if (revealed || !document.documentElement.classList.contains("nl-skin")) return;
    revealed = true;
    document.documentElement.classList.add("nl-revealed");
    const items = [...document.querySelectorAll(".zci-wrapper .zci, #links > .result, #links > .nav-link, .no-results")];
    if (reduced) {
      skeleton?.remove();
      return;
    }
    items.forEach((item, i) => {
      item.animate(
        [{ opacity: 0, transform: "translateY(8px)" }, { opacity: 1, transform: "none" }],
        { duration: ENTER_MS, delay: Math.min(i, 10) * STAGGER_MS, easing: EASE(), fill: "backwards" },
      );
    });
    const rows = skeleton ? [...skeleton.children] : [];
    rows.forEach((row, i) => {
      row.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 160, delay: i * STAGGER_MS, easing: EASE(), fill: "forwards" });
    });
    setTimeout(() => skeleton?.remove(), 160 + rows.length * STAGGER_MS + 50);
  }
  globalThis.__nlSearchReveal = reveal;

  // Keyboard: arrows (or j and k) move a highlight over the results, Enter opens the
  // highlighted one, `/` goes to the search field. Typing in a field is left alone.
  let active = -1;
  function results() {
    return [...document.querySelectorAll("#links > .result")];
  }
  function highlight(index) {
    const list = results();
    if (!list.length) return;
    active = Math.max(0, Math.min(list.length - 1, index));
    list.forEach((r, i) => r.classList.toggle("nl-active", i === active));
    list[active].scrollIntoView({ block: "nearest", behavior: reduced ? "auto" : "smooth" });
  }
  addEventListener("keydown", (e) => {
    if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
    const target = e.target;
    if (target instanceof HTMLInputElement || target instanceof HTMLSelectElement || target instanceof HTMLTextAreaElement) return;
    if (e.key === "ArrowDown" || e.key === "j") {
      highlight(active + 1);
      e.preventDefault();
    } else if (e.key === "ArrowUp" || e.key === "k") {
      highlight(active - 1);
      e.preventDefault();
    } else if (e.key === "Enter" && active >= 0) {
      results()[active]?.querySelector(".result__a")?.click();
      e.preventDefault();
    } else if (e.key === "/") {
      document.querySelector(".search__input")?.focus();
      e.preventDefault();
    }
  }, true);

  // Leaving for the next page or a new search: the results fade out while the next
  // page loads; that page's skeleton takes their place.
  addEventListener("submit", () => {
    if (reduced || !document.documentElement.classList.contains("nl-skin")) return;
    for (const el of document.querySelectorAll(".serp__results, .zci-wrapper")) {
      el.animate([{ opacity: 1, transform: "none" }, { opacity: 0, transform: "translateY(-6px)" }], { duration: 160, easing: EASE(), fill: "forwards" });
    }
  }, true);
  // Back to a page kept in memory: it is shown as it was left.
  addEventListener("pageshow", (e) => {
    if (!e.persisted) return;
    for (const el of document.querySelectorAll(".serp__results, .zci-wrapper")) el.getAnimations().forEach((a) => a.cancel());
  });

  function painted(state) {
    requestAnimationFrame(() => requestAnimationFrame(() => {
      try {
        report?.(state);
      } catch {
        // The browser no longer listens; the page reveals itself below.
      }
      // Without an answer the page does not wait for the browser.
      setTimeout(reveal, 600);
    }));
  }

  function ready() {
    try {
      if (!known()) {
        removeSkin();
        painted("plain");
        return;
      }
      document.documentElement.classList.add("nl-skin");
      drawSkeleton();
      painted("styled");
    } catch {
      // Anything unexpected leaves DuckDuckGo's own page, never a hidden one.
      removeSkin();
      painted("plain");
    }
  }
  if (document.readyState === "loading") {
    addEventListener("DOMContentLoaded", ready, { once: true });
  } else {
    ready();
  }
  } catch {
    document.adoptedStyleSheets = document.adoptedStyleSheets.filter((s) => s !== sheet);
  }
})
