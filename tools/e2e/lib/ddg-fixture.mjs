// A stand-in for DuckDuckGo's HTML results page (html.duckduckgo.com/html/), served by
// the HTTPS fixture under DuckDuckGo's hosts (lib/harness.mjs maps them), so that no
// check ever searches the real DuckDuckGo. The markup copies the structure of the real
// page (its classes and forms as read on 2026-12-06,
// results/search-ddg-page-2026-12-06), with made-up results and no script, under a
// strict Content-Security-Policy. The page is sent in two parts, the results
// `RESULTS_DELAY_MS` after the header, as a slow network would, so a check can look at
// the page before its results arrive.
//
// A query containing "changed markup" gets a page whose structure the skin does not
// know, as DuckDuckGo's might be after a redesign.

/** Every request to DuckDuckGo's hosts: method, host, path and query, form fields. */
export const ddgLog = [];
export const DDG_HOSTS = ["duckduckgo.com", "html.duckduckgo.com"];
export const RESULTS_DELAY_MS = 900;
const CSP = "default-src 'none'; img-src 'self' data:; style-src 'self'; form-action 'self'; frame-ancestors 'none'";
const escapeHtml = (t) => String(t).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

const RESULTS = [
  ["https://www.rust-lang.org/", "Rust Programming Language", "A language empowering everyone to build reliable and efficient software."],
  ["https://doc.rust-lang.org/book/", "The Rust Programming Language - The Rust Book", "An introductory book about Rust, from installation to ownership and beyond."],
  ["https://en.wikipedia.org/wiki/Rust_(programming_language)", "Rust (programming language) - Wikipedia", "Rust is a general-purpose programming language emphasizing performance, type safety and concurrency."],
  ["https://github.com/rust-lang/rust", "rust-lang/rust: Empowering everyone to build reliable software", "This is the main source code repository for Rust. It contains the compiler and the standard library."],
  ["https://crates.io/", "crates.io: Rust Package Registry", "The Rust community's crate registry."],
  ["https://blog.rust-lang.org/", "Rust Blog", "Empowering everyone to build reliable and efficient software."],
  ["https://play.rust-lang.org/", "Rust Playground", "A browser interface to the Rust compiler to experiment with the language."],
  ["https://www.reddit.com/r/rust/", "The Rust Programming Language - Reddit", "A place for all things related to the Rust programming language."],
];

const head = (q) => `<!DOCTYPE html>
<html><head><meta charset="utf-8"><meta name="referrer" content="origin">
<title>${escapeHtml(q)} at DuckDuckGo</title>
<link rel="stylesheet" href="/dist/h.css"></head>
<body class="body--html"><a name="top" id="top"></a>
<div><div class="site-wrapper-border"></div>
<div id="header" class="header cw header--html">
  <a title="DuckDuckGo" href="/html/" class="header__logo-wrap"><span class="header__logo">DuckDuckGo</span></a>
  <form name="x" class="header__form" action="/html/" method="post">
    <div class="search search--header">
      <input name="q" autocomplete="off" class="search__input" id="search_form_input_homepage" type="text" value="${escapeHtml(q)}">
      <input name="b" id="search_button_homepage" class="search__button search__button--html" value="" title="Search" type="submit">
    </div>
    <div class="frm__select"><select name="kl"><option value="" selected>All Regions</option><option value="es-es">Spain</option></select></div>
    <div class="frm__select frm__select--last"><select name="df"><option value="" selected>Any Time</option><option value="d">Past Day</option></select></div>
  </form>
</div>
`;

function results(q, offset) {
  const items = RESULTS.map(([url, title, snippet], i) => `
  <div class="result results_links results_links_deep web-result ">
    <div class="links_main links_deep result__body">
      <h2 class="result__title"><a rel="nofollow" class="result__a" href="${url}">${escapeHtml(offset ? `${title} (page ${offset / 10 + 1})` : title)}</a></h2>
      <div class="result__extras"><div class="result__extras__url">
        <a class="result__url" href="${url}">${escapeHtml(new URL(url).host)}</a>
      </div></div>
      <a class="result__snippet" href="${url}">${escapeHtml(snippet)} <b>${escapeHtml(q)}</b>.</a>
      <div class="clear"></div>
    </div>
  </div>`).join("");
  const next = `
  <div class="nav-link">
    <form action="/html/" method="post">
      <input type="submit" class="btn btn--alt" value="Next">
      <input type="hidden" name="q" value="${escapeHtml(q)}">
      <input type="hidden" name="s" value="${offset + 10}">
      <input type="hidden" name="dc" value="${offset + 11}">
      <input type="hidden" name="kd" value="-1">
    </form>
  </div>`;
  return `<div>
<div class="serp__results"><div id="links" class="results">${items}${next}
  <div class="feedback-btn"><a rel="nofollow" href="/feedback.html">Feedback</a></div>
  <div class="clear"></div>
</div></div></div></div>
<div id="bottom_spacing2"></div>
</body></html>`;
}

const changed = (q) => `<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>${escapeHtml(q)} at DuckDuckGo</title>
<link rel="stylesheet" href="/dist/h.css"></head>
<body><main class="serp-v2"><form class="searchbox" action="/html/" method="post"><input name="q" value="${escapeHtml(q)}"></form>
<ol class="answers">${RESULTS.slice(0, 3).map(([url, title]) => `<li class="answer"><a class="answer__link" href="${url}">${escapeHtml(title)}</a></li>`).join("")}</ol>
</main></body></html>`;

const STYLE = `body { margin: 0; font: 14px Arial, sans-serif; background: #fff; color: #222; }
.header { padding: 12px; border-bottom: 1px solid #ddd; }
.result { padding: 8px 12px; }
.result__a { color: #1a0dab; font-size: 18px; }
.result__url { color: #006621; }
.answer__link { color: #1a0dab; }`;

/**
 * Answers a request to one of DuckDuckGo's hosts; `false` when `req` is for another
 * host. Results pages need the form body for POSTs (the next page, a new search from
 * the page's own field).
 */
export function ddgAnswer(req, res, url) {
  const host = (req.headers.host ?? "").split(":")[0];
  if (!DDG_HOSTS.includes(host)) return false;
  let body = "";
  req.on("data", (d) => { body += d; });
  req.on("end", () => {
    const form = new URLSearchParams(body);
    const q = form.get("q") ?? url.searchParams.get("q") ?? "";
    ddgLog.push({ method: req.method, host, path: url.pathname, query: url.search, form: Object.fromEntries(form) });
    if (url.pathname === "/dist/h.css") {
      res.writeHead(200, { "content-type": "text/css", "content-security-policy": CSP });
      res.end(STYLE);
      return;
    }
    if (url.pathname !== "/html/" && url.pathname !== "/html") {
      res.writeHead(404, { "content-type": "text/plain" });
      res.end("not found");
      return;
    }
    res.writeHead(200, { "content-type": "text/html; charset=utf-8", "content-security-policy": CSP, "cache-control": "no-store" });
    if (q.includes("changed markup")) {
      res.end(changed(q));
      return;
    }
    const offset = Number(form.get("s") ?? url.searchParams.get("s") ?? 0) || 0;
    res.write(head(q));
    setTimeout(() => res.end(results(q, offset)), RESULTS_DELAY_MS);
  });
  return true;
}
