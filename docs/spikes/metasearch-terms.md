# Spike: metasearch candidates' terms of use, robots.txt and official APIs

Accessed: 2026-12-06. Scope: a desktop browser that, for each search the user types,
fetches one results page or API response per engine from the user's own machine (no
server, no crawling). This is a record of what each engine's documents say, not legal
advice.

Method: robots.txt fetched directly with curl. Terms pages fetched with curl and the
quoted sentences extracted from the raw HTML ("byte-verified"), except where marked
"not byte-verified" (the text was read through an HTML-to-text converter and not checked
against the raw bytes). No query was sent on purpose to any engine's search endpoint. Incident:
`https://duckduckgo.com/api` (a documentation URL) redirects to
`https://duckduckgo.com/?q=api&rpl=1`; it was opened twice (once through the HTML-to-text
converter, once with curl), so most likely two searches for "api" reached DuckDuckGo.

SearXNG facts come from `searx/settings.yml` and `searx/engines/*.py` on the `master`
branch (last commit touching settings.yml: 44427d4a87, 2026-12-03) and
docs.searxng.org. In SearXNG, `disabled: true` means shipped but off by default
(user can enable); `inactive: true` means not loaded at all unless the admin changes it.

## Cross-cutting findings

1. **No engine's terms carve out user-initiated metasearch.** None distinguishes "one
   request per user search from the user's own software" from crawling or bots. The only
   qualifiers found:
   - Mojeek: crawling is allowed per robots.txt, but "scraping" and "any automated
     means" are not (except authorised API users).
   - Ecosia: "beyond what a human user would normally generate", but next to an absolute
     "Any form of automated access ... is prohibited".
   - Mwmbl: "excessive automated queries".
   - Wikimedia: limits by identification tier (unidentified vs browser vs compliant
     User-Agent), and an explicit "interactive" case in API etiquette.
   - Bing (Rewards section only) defines a genuine search as excluding "a query entered by
     a bot, macro, or other automated ... means".
2. **robots.txt and contract.** RFC 9309 (https://www.rfc-editor.org/rfc/rfc9309.txt)
   scopes itself to crawlers: "Crawlers are automated clients." and "These rules are not
   a form of access authorization." Whether robots.txt binds a one-off user-triggered
   fetch is not settled by the RFC. Two engines write robots.txt into their terms, which
   gives `Disallow: /search` contractual weight there: **Google** ("using automated
   means to access content ... in violation of the machine-readable instructions on our
   web pages (for example, robots.txt files ...)") and **Mojeek** ("crawling ... is
   permissible if done in accordance with the provisions of the robots.txt file").
3. **Three different constraints bite.** For each engine the table at the end separates
   (a) an automation/scraping clause, (b) a display/reproduction clause (DuckDuckGo,
   Qwant), and (c) API key distribution (Brave, Marginalia, Mojeek, Yep, Yandex): in an
   open-source, serverless browser a key can only be the user's own (bring your own key).
4. **IP blocking lands on the user.** Requests come from the user's IP. A bot block
   (DuckDuckGo's bot blocker, Mojeek's and Startpage's proof-of-work captchas, Google's
   `/sorry` page) then affects the user's normal use of that engine too.

---

## Mojeek

- ToS: https://www.mojeek.com/about/terms.html ("Mojeek Terms of Service"; no date on
  the page). Byte-verified, section 3.5:
  > "(d) use or access Our Services by any automated means (unless you are an authorised
  > Mojeek API user); (e) crawling the Services is permissible if done in accordance with
  > the provisions of the robots.txt file, however, scraping the Services without Our
  > prior consent is expressly prohibited."
- Advertising terms repeat (d): https://www.mojeek.com/ads/terms/ (not byte-verified).
- robots.txt (https://www.mojeek.com/robots.txt):
  `User-agent: *` / `Disallow: /search`, `/url`, `/focus/dashboard`, `/eval`, `/image?`
  (comment: "Let's treat everybody the same, bad bots will ignore it anyway.").
- Official API: yes. `https://api.mojeek.com/search`, parameter `api_key`, `fmt=json`
  (default XML) — https://www.mojeek.com/support/api/search/request_parameters.html.
  Pricing (https://www.mojeek.com/services/search/web-search-api/, not byte-verified):
  Startup £2 per 1,000 requests, 5 queries/s, 100,000/day; Business £3 per 1,000,
  10 q/s, 400,000/day; "sign up to our Startup Plan and claim a free credit"; "A bank card
  is required to open an account"; "We don't require attribution"; "you can combine our
  Search API results with other data sources such as other web search suppliers."
  The API agreement itself was not read (UNVERIFIED).
- SearXNG: engine `mojeek` ships `inactive: true`, comment "uses a Proof of Work CAPTCHA
  that requires much computer power to solve"; the engine solves an ALTCHA challenge
  (`/captcha/challenge`, `/captcha/verify`) and scrapes HTML (`use_official_api: False`).
- Verdict: **ToS forbids automated access to the website; paid API (BYO key, card
  required) is the sanctioned route.**

## Brave Search

- Website terms: search.brave.com/help links to https://brave.com/terms-of-use/ ("LAST
  UPDATED May 11, 2023") as its terms. Byte-verified, no clause names scraping or bots;
  the relevant one:
  > "(i) take any action that imposes or may impose an unreasonable or disproportionately
  > large load on Brave's (or its third party providers') infrastructure; ... (iii)
  > bypass any measures Brave may use to prevent or restrict access to the Service"
- API terms: https://api-dashboard.search.brave.com/terms-of-service ("SEARCH API TERMS
  OF USE Last updated: 1 Sep, 2026"). Byte-verified:
  > "Customer shall keep the API Key secure, may not share the API Key with any third
  > party other than its affiliates, contractors and agents that need to know the API."

  > "Customer shall ensure that each End User is bound by a written agreement with
  > Customer pursuant to which such End User agrees to be bound by obligations
  > substantially similar to those in section 3(b)"

  > "store, cache, or create a database of Search Results, in whole or in part, other than
  > transient storage required for operation of Customer Applications"; "(xii)
  > redistribute, resell, or sublicense the Search Results"

  Attribution is optional: "Customer may provide attribution ... If Customer elects to
  provide attribution, such attribution shall ... consist of the language "POWERED BY
  BRAVE" plus Provider's logo". The API terms define "Website" as api.search.brave.com
  and do not mention scraping search.brave.com.
- robots.txt (https://search.brave.com/robots.txt): `User-agent: *` /
  `Disallow: /search` (with `Allow: /search?conversation=` and
  `Allow: /search*&conversation=`), also `Disallow: /images`, `/news`, `/videos`,
  `/api`. `https://api.search.brave.com/robots.txt` returned 403.
- Official API: `https://api.search.brave.com/res/v1/web/search`, header
  `X-Subscription-Token`. https://brave.com/search/api/ (not byte-verified): Search plan
  "$5 per 1,000 requests", "50 queries per second", "Includes $5 in free credits every
  month"; the page header elsewhere says "Up to $20 in free calls every month"
  (contradictory; UNVERIFIED which applies); credit card required "To prevent abuse";
  storing results or training "Yes, with a custom plan."
- SearXNG: `brave` (scrapes search.brave.com, `use_official_api: False`) ships
  `disabled: true` for web; `brave.images/videos/news` enabled; `braveapi` (official
  API, `require_api_key: True`) ships `inactive: true`. No captcha note in the engine.
- Verdict: **API requires key and is paid (monthly free credit); key must be the user's
  own (no sharing, end-user agreement clause). Website scraping is not explicitly
  forbidden but robots.txt disallows /search.**

## DuckDuckGo

- ToS: https://duckduckgo.com/terms ("Last updated January 7, 2025", not byte-verified): no
  sentence on automation, scraping or bots; requires compliance with the AUP.
- AUP: https://duckduckgo.com/acceptable-use (no date). Byte-verified, "you agree not
  to":
  > "Frame, inline link, or similarly display any portion of the services within another
  > service" ... "Sell or resell any portion of the services" ... "Interfere with or
  > disrupt the integrity or performance of the services"
- Partnerships page:
  https://duckduckgo.com/duckduckgo-help-pages/company/partnerships. Byte-verified:
  > "Please don't include our search results in any sort of frame (whether desktop or
  > mobile) that makes our site embedded within another Web application with the notable
  > exception of browser integration. ... For clarity, browser integration where there is
  > an address bar and our site (with branding) takes up the full screen is just fine and
  > encouraged! Please don't use our URL parameters to strip our branding from our site."

  Reading: the sanctioned browser integration is DuckDuckGo as a full-screen, branded
  search engine, not parsed and re-rendered results.
- robots.txt:
  - https://duckduckgo.com/robots.txt: `Disallow: /lite`, `Disallow: /html`,
    `Disallow: /*?`, `Allow: /?*`.
  - https://html.duckduckgo.com/robots.txt and https://lite.duckduckgo.com/robots.txt:
    `Allow: /`, with the comment "Ensure all paths are crawled so their noindex
    tags/headers are respected." (indexing hygiene, not a permission to scrape).
  - https://api.duckduckgo.com/robots.txt: `Disallow: /`.
- Official API: only the Instant Answer API (`api.duckduckgo.com`), no full web results.
  Its official documentation could not be retrieved (duckduckgo.com/api redirects to a
  search). SearXNG: "is no longer documented". The claims "free, no key" and "attribution
  required" come from a third party (apis.io) only: UNVERIFIED. For API, syndication or
  full results the partnerships page lists bd@duckduckgo.com.
- SearXNG: `duckduckgo` enabled by default, scrapes `https://html.duckduckgo.com/html/`
  (POST). Docs (https://docs.searxng.org/dev/engines/online/duckduckgo.html): "In DDG's
  bot blocker, the IP will be blocked (DDG does not have a client session!)"; the `vqd`
  token "is needed to pass DDG's bot protection"; "there were also changes to the bot
  blocker in the period of Q3/Q4 2025"; queries over 499 characters are refused.
  `ddg definitions` (Instant Answer API) ships `disabled: true`.
- Verdict: **no automation clause, but the AUP forbids displaying any portion of the
  services within another service; no full-results API. Usable as a full-screen
  branded engine, not as a parsed metasearch source (without DDG's agreement).**

## Wikipedia (Wikimedia)

- Terms of Use: https://foundation.wikimedia.org/wiki/Policy:Terms_of_Use ("went into
  effect on June 7, 2023"). Byte-verified:
  > "Engaging in automated uses of the Project Websites that are abusive or disruptive of
  > the services, violate acceptable usage policies where available, or have not been
  > approved by the Wikimedia community"
- User-Agent policy:
  https://foundation.wikimedia.org/wiki/Policy:Wikimedia_Foundation_User-Agent_Policy
  (not byte-verified): "Scripts should use an informative User-Agent string with contact
  information, or they may be blocked without notice."; JavaScript clients that cannot
  set the User-Agent "are encouraged to include the Api-User-Agent header".
- API etiquette: https://www.mediawiki.org/wiki/API:Etiquette (not byte-verified): "There
  is no hard speed limit on read requests, but be considerate and try not to take a site
  down."; "Do not simply copy the user-agent of a popular web browser."; `maxlag` is for
  tasks where "a user is not waiting for the result".
- Rate limits: https://www.mediawiki.org/wiki/Wikimedia_APIs/Rate_limits (edited 8 Nov
  2026, "new in 2026 ... subject to change", not byte-verified): per minute per client,
  unidentified (only an IP) 10; unauthenticated browser requests 200; unauthenticated
  bots with compliant User-Agent 200; HTTP 429 with Retry-After when exceeded.
  Robot policy https://wikitech.wikimedia.org/wiki/Robot_policy (16 Mar 2026): Action
  API 1 concurrent request, 5 req/s; REST API 3 concurrent, 5 req/s (unauthenticated).
- robots.txt (https://en.wikipedia.org/robots.txt): `Disallow: /w/` (which covers
  `/w/api.php` itself) and `Disallow: /api/` (exceptions:
  `/w/api.php?action=mobileview&`, `/w/load.php?`, `/api/rest_v1/?doc`);
  `Disallow: /wiki/Special:`. The API is nonetheless the documented public interface,
  and the etiquette and rate-limit pages explicitly cover automated reads.
- Official API: yes, no key. Action API `https://en.wikipedia.org/w/api.php?
  action=query&list=search&srsearch=...&format=json` (`srlimit` 1-500, default 10;
  https://www.mediawiki.org/wiki/API:Search); REST `.../api/rest_v1/page/summary/{title}`.
  Licence: contributors license text under "Creative Commons Attribution-ShareAlike 4.0
  International License ("CC BY-SA 4.0"), and GNU Free Documentation License" (Terms of
  Use, byte-verified), so extracts shown need attribution and share-alike. The exact
  attribution form required for search snippets was not researched (UNVERIFIED).
- SearXNG: `wikipedia` enabled (infobox), uses REST summary, `use_official_api: True`,
  and refuses to run without `general.contact_url` (for the User-Agent).
- Verdict: **official endpoint usable without key; send a descriptive User-Agent (or
  Api-User-Agent) with the project URL to get 200/min rather than 10/min.**

## Marginalia Search

- ToS: no terms-of-service page found (UNVERIFIED that none exists).
- API page: https://about.marginalia-search.com/article/api/ ("Updated 2025-12-08", not
  byte-verified): endpoint `https://api2.marginalia-search.com/search`, key in `API-Key`
  header; old `api.marginalia.nu` / `api.marginalia-search.com` "will work as long as the
  project does, but will not receive new functionality". On the `public` key: "If you
  want to develop an integration but do not yet have a key, you can use the key
  `public`." / "this key cannot create custom filters, and often hits a rate limit." /
  "This key has a shared rate limit across all consumers; when the limit is hit, HTTP 503
  is returned." Free non-commercial key by email ("The email step is necessary to prevent
  mass signup abuse"); results "Provided under CC-BY-NC-SA 4.0"; commercial keys have no
  attribution requirement.
- robots.txt (https://marginalia-search.com/robots.txt; search.marginalia.nu redirects
  there): `Disallow: /search`, `/search/`, `/browse/`, `/site/`, `/wiki/`, `/explore/`,
  `/links/`. `api2.marginalia-search.com/robots.txt`: 404.
- SearXNG: `marginalia` ships `disabled: true`, `inactive: true`, requires `api_key`
  (filters "can not be used with the public API key").
- Verdict: **official API; `public` key is for experimentation with a shared limit.
  Shipping `public` or one key to every user of a browser is not covered by the docs:
  ask Marginalia. Results CC-BY-NC-SA (non-commercial, attribution, share-alike).**

## Startpage

- ToS: https://www.startpage.com/en/terms/ ("These Terms were last updated on April 10,
  2025"). Byte-verified:
  > "you will not (directly or indirectly) ... (iv) use any robot, spider,
  > search/retrieval application, or other automated device, process or means to access,
  > retrieve, copy, scrape, or index any portion of our Services or Content."
  "Content" explicitly includes "search results".
- robots.txt (https://www.startpage.com/robots.txt): `Disallow: /cgi-bin/`, `/do/`,
  `/sp/`, `/av/` (plus `Noindex:` for the same paths). The search form posts to
  `/sp/search` (SearXNG `startpage.py`: `search_url = base_url + "/sp/search"`), so the
  search path is disallowed.
- Official API: none found (UNVERIFIED).
- SearXNG: `startpage` ships `inactive: true`, "uses a Proof Of Work captcha"
  (https://github.com/searxng/searxng/pull/6669); docs: "Startpage requires solving an
  Anubis POW captcha (difficulty 4)"; without the `sc` code "Startpage considers the
  request is from a bot."
- Verdict: **ToS forbids automated access (names "search/retrieval application");
  no API.**

## Qwant

- ToS: https://help.qwant.com/hc/en-us/articles/51727575846545-Terms-of-Service
  (reached from about.qwant.com/en/legal/qwant-search/; "November 02, 2026 ... Updated";
  English is a translation, French prevails). Byte-verified:
  > "Unless explicitly agreed otherwise, no licence to use the QWANT Application
  > Programming Interfaces (API) is granted to the User for any use other than within the
  > framework of the Services published by QWANT. Consequently, no collection and no
  > reproduction of search results is authorised other than the exceptions provided for
  > and strictly limited by law."
- robots.txt (https://www.qwant.com/robots.txt): `User-agent: *` /
  `Disallow: /?*q=*` (and the same for a long list of AI agents by name, including
  user-triggered agents such as ChatGPT-User, Claude-User, Perplexity-User).
  https://api.qwant.com/robots.txt: 404.
- Official API: no public one. `api.qwant.com/v3/search/` is the site's internal API
  (SearXNG: "undocumented but can be reverse engineered"). The Qwant/Ecosia joint index
  Staan sells a search API (press coverage); pricing and terms UNVERIFIED.
- SearXNG: `qwant` ships `disabled: true`; keeps a `datadome` cookie cache (anti-bot
  vendor); max 5 pages.
- Verdict: **ToS forbids collection and reproduction of results; internal API not
  licensed.**

## Yandex

- Search licence: https://yandex.com/legal/termsofuse/en/ ("Date of publication:
  29.12.2025"). Byte-verified: "3.5. Yandex reserves the right not to process queries
  from any Users, websites or programs that violate the terms hereof."
- General user agreement: https://yandex.com/legal/rules/en/ ("Date of publication:
  13.10.2021"). Byte-verified: "Yandex may prohibit automatic requests to its servers as
  well as terminate acceptance of any automatically generated information".
- robots.txt (https://yandex.com/robots.txt): `User-agent: *` / `Disallow: /search`,
  `Disallow: /?`, `/msearch`, `/sitesearch`.
- Official API: Yandex Cloud Search API (paid, Yandex Cloud account and API key; SearXNG
  `yandex_api` passes `Authorization: Api-Key` plus a folder id). Pricing
  (https://aistudio.yandex.ru/docs/en/search-api/pricing, not byte-verified): daytime
  synchronous about $4.00 per 1,000, night-time synchronous about $3.00, night-time
  deferred about $0.21; no free tier stated. Status of the old XML API (xml.yandex.*):
  UNVERIFIED.
- SearXNG: `yandex` (scraper) ships `disabled: true`; `yandex api` ships
  `inactive: true`.
- Verdict: **terms reserve the right to prohibit automatic requests; robots disallows
  /search; paid API with key.** (Also consider sanctions/jurisdiction before
  integrating; not researched here.)

## Mwmbl

- Terms: https://mwmbl.org/terms ("Effective Date: 10th May 2025"). Byte-verified,
  prohibited:
  > "Engaging in scraping, excessive automated queries, or activities that may degrade
  > system performance or violate fair use principles."
  Data (index, crawled data) is CC BY-NC-SA 4.0. The keyed "Crawling API" is for
  submitting crawl data, not search.
- robots.txt: https://mwmbl.org/robots.txt and https://api.mwmbl.org/robots.txt both 404
  (no robots.txt).
- https://mwmbl.org/opensearch.xml: search template `https://mwmbl.org/search?q=`,
  suggestions `https://mwmbl.org/api/v1/search/complete?q=`, and
  `<SyndicationRight>open</SyndicationRight>`.
- API: SearXNG uses `https://api.mwmbl.org/api/v1/search/?s=<query>` (JSON, no key,
  `use_official_api: True`); no official documentation of this endpoint found. Whether it
  is live today: UNVERIFIED (not queried).
- SearXNG: `mwmbl` ships `disabled: true`; docstring calls Mwmbl "little more than an
  idea together with a proof of concept ... on a small index."
- Verdict: **keyless JSON endpoint (undocumented; SearXNG ships its engine disabled).
  Signals in favour: `<SyndicationRight>open</SyndicationRight>` in Mwmbl's own
  opensearch.xml and the "excessive" qualifier in its terms; but "scraping" is forbidden
  and per-search API use is not explicitly permitted: ask Mwmbl. Results CC BY-NC-SA.**

## Ecosia

- Terms: https://www.ecosia.org/terms-of-service (no date found). Byte-verified:
  > "Any form of automated access to our website or services is prohibited. You may only
  > access Ecosia personally through standard, non-automated means ... you must not:
  > collect, extract, or process data or content from Ecosia by automated means; send
  > requests to our servers at a volume or frequency beyond what a human user would
  > normally generate"
- robots.txt (https://www.ecosia.org/robots.txt): `Disallow: /search`, `/images`,
  `/news`, `/videos`, `/google`, ...; `Crawl-delay: 10`.
- Official API: none found for Ecosia itself (UNVERIFIED); results partly from Staan
  (Qwant/Ecosia joint venture), whose API pricing is UNVERIFIED.
- SearXNG: no Ecosia engine (no `ecosia.py` in `searx/engines`, nothing in settings.yml
  at 44427d4a87).
- Verdict: **ToS forbids any automated access.**

## Yep (Ahrefs)

- Consumer site: https://yep.com/ , /terms-of-service, /about and /robots.txt answered
  403 (Cloudflare "Just a moment..." challenge) or 404 to curl. Consumer terms not read:
  UNVERIFIED. A search snippet attributes Yep terms (last modified March 26, 2026) to
  Ahrefs Pte. Ltd. with a ban on building a competing product: UNVERIFIED.
- robots.txt: https://yep.com/robots.txt 404 (behind challenge);
  https://api.yep.com/robots.txt 404.
- Official API: Yep Search API (https://platform.yep.com/, not byte-verified): "$2 /1,000"
  requests, "Up to 50 results per query", "$15 free credit on signup. No card required.",
  API key required for HTTP (`GET|POST /api/v1/search`); rate limits and display rules
  not read (UNVERIFIED).
- SearXNG: `yep` ships `disabled: true`; scrapes `https://api.yep.com/search` with
  yep.com Referer/Origin (`use_official_api: False`).
- Verdict: **paid API with key (signup credit); consumer ToS UNVERIFIED; site sits behind
  a bot challenge.**

## Google (record only)

- ToS: https://policies.google.com/terms?hl=en ("Effective July 30, 2026"). Byte-verified:
  > "using automated means to access content from any of our services in violation of the
  > machine-readable instructions on our web pages (for example, robots.txt files that
  > disallow crawling, training, or other activities)"
- robots.txt (https://www.google.com/robots.txt): `User-agent: *` / `Disallow: /search`
  (`Allow: /search/about`, `/search/howsearchworks`).
- Official API: Custom Search JSON API
  (https://developers.google.com/custom-search/v1/overview, not byte-verified): "closed to
  new customers"; existing customers "have until January 1, 2027 to transition"; 100
  free queries/day, $5 per 1,000, key required.
- SearXNG: `google` ships `disabled: true`; engine detects the `/sorry` (captcha) page.
- Verdict: **ToS forbids automated access contrary to robots.txt, which disallows
  /search; API closed to new customers.**

## Bing (record only)

- Microsoft Services Agreement: https://www.microsoft.com/en-us/servicesagreement
  ("Published: July 30, 2026 Effective: September 30, 2026"). Byte-verified: "Don't
  circumvent any restrictions on access to, usage, or availability of the Services
  (e.g., attempting to "jailbreak" an AI system or impermissible scraping)." Rewards
  section: a "Search" excludes "a query entered by a bot, macro, or other automated or
  fraudulent means of any kind".
- robots.txt (https://www.bing.com/robots.txt): `User-agent: *` / `Disallow: /search`.
- Official API: Bing Search APIs retired August 11, 2025
  (https://learn.microsoft.com/en-us/lifecycle/announcements/bing-search-api-retirement);
  replacement is "Grounding with Bing Search" for Azure AI Agents.
- SearXNG: `bing` ships `disabled: true`.
- Verdict: **ToS forbids "impermissible scraping"; robots disallows /search; no web
  search API any more.**

---

## Summary table

| Engine | robots.txt, search path | ToS: automation | ToS: display / reproduction | Official API | Key distribution | Verdict |
|---|---|---|---|---|---|---|
| Mojeek | Disallow /search | Forbidden ("any automated means", "scraping") | — | api.mojeek.com, £2-3/1k, free credit, card | BYO key | ToS forbids; paid API |
| Brave | Disallow /search | Load/bypass only (brave.com terms) | API: no storage beyond transient, no redistribution | api.search.brave.com, $5/1k, monthly free credit | No sharing; end-user agreement | API with BYO key |
| DuckDuckGo | /html,/lite disallowed on duckduckgo.com; html./lite. Allow / (noindex hygiene); api. Disallow / | No clause | AUP forbids displaying any portion within another service; full-screen branded integration encouraged | Instant Answers only (no web results) | — | Use as branded full-screen engine, not parsed |
| Wikipedia | Disallow /w/, /api/ | Forbids automated uses that are abusive, disruptive, or "not been approved by the Wikimedia community"; API docs invite automated reads | CC BY-SA | Action/REST API, no key | None needed | Official endpoint usable without key |
| Marginalia | Disallow /search | No ToS found | CC-BY-NC-SA 4.0 | api2.marginalia-search.com; `public` key shared, 503 on limit | Ask Marginalia | Official API; key policy for a browser unclear |
| Startpage | Disallow /sp/, /do/ | Forbidden (names "search/retrieval application") | — | None found | — | ToS forbids |
| Qwant | Disallow /?*q=* | — | No collection or reproduction of results | No public (internal api.qwant.com unlicensed) | — | ToS forbids |
| Yandex | Disallow /search | May prohibit automatic requests | — | Yandex Cloud Search API, ~$4/1k | BYO key + cloud account | Paid API |
| Mwmbl | No robots.txt | Forbids scraping, "excessive" automated queries | CC BY-NC-SA | api.mwmbl.org/api/v1/search (undocumented, keyless) | None | Keyless endpoint; opensearch says SyndicationRight open; ask |
| Ecosia | Disallow /search | Forbidden (any automated access) | — | None found | — | ToS forbids |
| Yep | UNVERIFIED (challenge) | UNVERIFIED | UNVERIFIED | platform.yep.com, $2/1k, $15 credit | BYO key | Paid API |
| Google | Disallow /search | Forbidden contrary to robots.txt | — | CSE closed to new customers (ends 2027-01-01) | — | ToS forbids |
| Bing | Disallow /search | "impermissible scraping" | — | Retired 2025-08-11 | — | ToS forbids |
