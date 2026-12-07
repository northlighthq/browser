# 0070. Search: DuckDuckGo's page in the browser's look, and a card of other sources

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

A search sent to one engine gives that engine the query, the address, its cookies and
every result the user opens. Metasearch services such as SearXNG spread the query over
several engines, but they run on a server, and the project runs none. The question was
whether the browser itself could do the metasearch: send the query to several sources,
merge their answers and show them on a page of its own.

Evidence, gathered before deciding:

- **What answers.** `docs/spikes/metasearch.md` and
  `results/metasearch-spike-2026-12-06/` measured fourteen engines from one address at
  a low rate. DuckDuckGo's HTML endpoint, Brave Search, Mwmbl and Wikipedia answered
  every search; Mojeek, Startpage, Qwant, Yandex and Ecosia answered with a captcha, a
  challenge or a 403. Google and Bing were not queried.
- **What the terms say.** `docs/spikes/metasearch-terms.md` and
  `docs/spikes/metasearch-sources.md` quote each source's terms. DuckDuckGo, the only
  general engine that answered and keeps its links recoverable, forbids displaying "any
  portion of the services within another service": a results page of the browser that
  draws DuckDuckGo's results is, on the conservative reading, exactly that. Brave Search
  links every result through an opaque redirect (`/go/v1/`). Wikipedia, Wikidata, Stack
  Exchange, GitHub, Hacker News (Algolia), arXiv and Openverse document public APIs
  usable without a key, some with attribution duties.
- **DuckDuckGo's own settings.** Its URL parameters
  (https://duckduckgo.com/duckduckgo-help-pages/settings/params, read 2026-12-06) set
  the theme (`kae`), colours, fonts and more; the page says they "are intended for
  individual use" and asks apps and extensions not to remove the branding and ad
  parameters, because of partnership contracts.
- **Licensed results.** Google's Custom Search JSON API takes no new customers and ends
  on 2027-01-01 (https://developers.google.com/custom-search/v1/overview); Microsoft
  retired the Bing Search APIs on 2025-08-11
  (https://learn.microsoft.com/en-us/lifecycle/announcements/bing-search-api-retirement).
  The Brave Search API charges "$5 per 1,000 requests" with "$5 in free credits every
  month" (https://brave.com/search/api/, read 2026-12-06; the same page also says "Up to
  $20 in free calls every month", so the free amount is UNVERIFIED), and its terms
  forbid sharing a key, so the browser cannot ship one.

## Decision

The browser offers **Search** as one of the built-in engines in Settings, Search &
address bar, "Search engine": DuckDuckGo's own results page, loaded in the tab like any
site, wearing the browser's look, with a card of answers from other sources beside it.
The browser never extracts DuckDuckGo's results. DuckDuckGo stays the default engine;
Search is the user's choice.

Making Search the default for new profiles is a later step, taken in an amendment or a
new ADR once all of these hold:

- the user can choose the card's sources, or turn the card off, in settings and in the
  first-run flow, so that a new profile does not send every search to five more hosts
  without being asked;
- the claims about the card that no test covers yet (`docs/security/claims.md`,
  "Search": private tabs, DuckDuckGo's own searches, the request flags, the answer cap)
  have tests;
- the skin has kept up with DuckDuckGo's markup for at least one release cycle of
  testers' builds, without reports of the page falling back to DuckDuckGo's own look
  that a release did not fix;
- the end-to-end checks of the address bar pass with Search as the default engine.

### Why DuckDuckGo's own page

Loading DuckDuckGo's page on DuckDuckGo's domain, restyled the way user styles, dark
modes and content blockers restyle sites, is the user using DuckDuckGo, not another
service showing its results. This is the project's reading of the terms, not legal
advice. It follows that:

- the address bar shows DuckDuckGo's real address and origin, as for any site;
- DuckDuckGo's ads are treated by the shield as on any site, with no special removal,
  and the browser never sets `k1` (ads) or `t` (source), nor removes `ko` (header);
- Search opens DuckDuckGo's HTML endpoint (`html.duckduckgo.com/html/`): its whole
  page, results included, is one document of about 5 KB without scripts, against about
  80 requests and 29 scripts for the main page (`results/search-ddg-page-2026-12-06`),
  so the skin styles results that are there when the document is parsed;
- the one parameter set is `kd=-1`, DuckDuckGo's "Redirect" setting off, which links
  results straight to their targets instead of through its `/l/` click redirect. The
  HTML endpoint ignores the theme and colour parameters, and the user's colours are
  never sent in the address anyway: a theme's exact colours would set the user apart.

### The skin

On DuckDuckGo's search pages only, the browser adds a stylesheet and a script to an
isolated world of the tab (`Page.addScriptToEvaluateOnNewDocument` with a world name,
through a DevTools session of the browser's own, as plugins' content scripts are,
ADR 0035), registered before the search is loaded and removed when the tab leaves
DuckDuckGo's search pages. Never the main world. The stylesheet is adopted at document
start, before the first paint, with colours from the user's theme tokens. The script
rebuilds the layout, reveals results with a staggered entry, adds keyboard navigation
and hover and focus feedback, and fades the results out when DuckDuckGo's own forms
leave for the next page or a new search, whose page then reveals its results again.
Cross-document view transitions (`@view-transition { navigation: auto; }`) were
tried for that and never started in CEF 158, not even when the page itself opted in
(`tools/spike-metasearch/skin-experiments.mjs`); the stylesheet adopted from the
isolated world was in effect before the page's first script, and the world's binding
was invisible to the page. It reads nothing out of the page for anyone and sends
nothing anywhere; its one message to the browser is that the styled page has painted.
When DuckDuckGo's markup is not what it expects, it removes itself and the page keeps
DuckDuckGo's own look. `prefers-reduced-motion` turns every animation off.

### The skeleton veil

When the user submits a search, the page area is covered at once by a skeleton in the
browser's theme, drawn by the browser's own interface (nothing is fetched first: no
prefetch or preconnect). When the skin reports that DuckDuckGo's page has painted, the
veil goes, the page under it drawing the same skeleton at the same place, and the
results replace the skeleton rows. If no report comes in time, the veil goes anyway and
the page shows as it is.

### The card of sources

Beside the results, a card drawn by the browser's interface (not injected into
DuckDuckGo's page) fills as other sources answer: Wikipedia, Wikidata, Stack Overflow
(Stack Exchange's API), GitHub's repository search and Hacker News (Algolia's search),
three items each. Their terms allow this use without a key
(`docs/spikes/metasearch-sources.md`). Each item links straight to its target; each
source shows a skeleton, then its items or why it has none, and its credit line; Stack
Overflow's items name their author and CC BY-SA version, as that licence asks. The card
is a window of the UI page laid out after the pages in the page area (like the dock's
parts), shown only while the active tab shows Search's results, outside split view and
page fullscreen. Its links go through the browser's commands; its own document never
navigates.

The card's requests follow the rules of a search the user caused:

- one request per source per search from the address bar; no prefetching, background
  or speculative requests; none for DuckDuckGo's next page or in-page searches (the
  card keeps the query it answered and says which); none from private tabs; no retry;
- Chromium's network stack (`navigation::fetch`) in an in-memory request context of
  their own, without cookies, cache, referrer or followed redirects, with `Sec-GPC`
  following the user's choice and no header naming the browser;
- answers of at most 256 KB read by the `metasearch` crate (`card`), pure and without
  `unsafe`, on CEF's UI thread as search suggestions are: plain text without control,
  bidirectional or invisible characters, links only `http(s)` without credentials.

Still to come (not built): choosing sources per category in settings and onboarding,
collapsing the card, arXiv, Openverse and Mwmbl, and Brave or Mojeek with the user's
own key. Keys for paid sources will be sealed in the Passwords keyring, never in
`settings.json`, never logged, sent only to that source's API host; while the keyring
is locked the source is skipped and the card says why.

### Next steps (not decided here)

- A merged metasearch mode with per-result attribution, on a results page of the
  browser.
- Brave Search's page, with its `/go/` redirects marked.
- Google through a hidden renderer, opt-in, and that renderer as the one retry after a
  challenge.
- Search over Tor (Arti) as a maximum-privacy mode.

## Consequences

- DuckDuckGo sees each search as it would from any browser (address, query, User-Agent),
  and the user's clicks on its links as DuckDuckGo arranges them. The card's sources see
  the query and the address, nothing else.
- DuckDuckGo can change its markup at any time; the skin then falls back to DuckDuckGo's
  own look until a release updates it. The veil never stays up.
- An isolated world and a DevTools session exist in a tab only while it shows Search's
  results pages.
- The card adds requests to every search made with Search: one per source.

Rejected alternatives:

- **Our own results page drawing DuckDuckGo's results**: against DuckDuckGo's display
  clause on the conservative reading.
- **Licensed Google or Bing results**: closed or retired; what is left needs a partner
  agreement and a server of the project.
- **A metasearch server of the project or a SearXNG instance**: a server would see every
  query.
- **Colours in DuckDuckGo's URL parameters**: they would mark the user's searches.
- **The skin in the main world**: the page's scripts could reach and change it.

Revisit if DuckDuckGo objects, if its markup changes faster than releases follow, or if
a general engine with a documented, allowed API appears.
