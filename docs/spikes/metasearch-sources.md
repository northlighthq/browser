# Additional metasearch sources: API endpoints, limits and terms

Date: 2026-12-06

Scope: documentation, policy and terms pages, plus robots.txt files. No search or
API endpoint was called with a query. Quotes come from the raw page text, fetched
with curl and stripped of HTML, unless they are marked *not byte-verified*.

Usage model assumed: the user types a search, and the browser sends one request per
enabled source. There is no prefetching and no background querying. The next page is
fetched only when the user asks, with at most one retry after a network error.
Requests carry no cookies, no referrer and the normal Chrome User-Agent. Results show
their source and a "see on <source>" link.

Notes that apply to every source:

- **robots.txt.** Several hosts disallow their API paths for crawlers:
  export.arxiv.org `/`, nominatim `/search`, api.openverse.org `/v1/images/` and
  stract.com `/api/`. These rules address crawlers. They are a signal of intent, not
  a ban on documented API use.
- **Shared IP addresses.** All per-IP limits are shared by everyone behind the same
  address (an office NAT or a carrier-grade NAT). GitHub's 10 searches per minute is
  the only limit here that a busy shared address could realistically reach.

---

## 1. Stract

URLs read:
- https://stract.com/
- https://stract.com/robots.txt
- https://github.com/StractOrg/stract (repository page)
- https://docs.stract.com/ (TLS failure, see below)

Findings:
- The repository page says: "This repository was archived by the owner on Apr 2,
  2026. It is now read-only." The license is AGPL-3.0.
- docs.stract.com fails TLS verification ("no alternative certificate subject name
  matches target hostname").
- stract.com now serves an unrelated product: "Stract: Track your brand and find the
  voices your audience trusts … Find the right media contacts for your story." Its page
  configures `API_BASE: api.stract.com`.
- robots.txt: `Disallow: /api/`.
- The historical endpoint (`POST /beta/api/search` with a JSON body) was not
  verified. The service it belonged to is gone.

SearXNG: no Stract engine. `searx/engines/stract.py` returns 404 and settings.yml has
no `stract` entry.

**Verdict: do not use.** The open-source index has been discontinued. The domain and
`api.stract.com` now belong to an unrelated commercial service, so sending users'
queries there would hand them to a third party.

---

## 2. Wikidata (Action API)

URLs read:
- https://www.wikidata.org/w/api.php?action=help&modules=wbsearchentities
- https://foundation.wikimedia.org/wiki/Policy:Wikimedia_Foundation_User-Agent_Policy
- https://www.mediawiki.org/wiki/API:Etiquette
- https://www.mediawiki.org/wiki/Wikimedia_APIs/Rate_limits
- https://wikitech.wikimedia.org/wiki/Robot_policy
- https://foundation.wikimedia.org/wiki/Policy:Wikimedia_Foundation_API_Usage_Guidelines
- https://www.wikidata.org/wiki/Wikidata:Licensing

**Endpoint.** `GET https://www.wikidata.org/w/api.php?action=wbsearchentities&search=<q>&language=<lang>&uselang=<lang>&type=item&limit=<n>&format=json`
- Matches labels and aliases.
- For full-text search, use `action=query&list=search` instead.
- No key is needed.

**Pagination.** "limit … The value must be between 0 and 50. Default: 7". "continue:
Offset where to continue a search … between 0 and 10,000."

**Response.** JSON.

**Identification.** The User-Agent policy covers browser requests directly:
- "Browser-based applications written in JavaScript are typically forced to send the
  same User-Agent header as the browser that hosts them. This is not a violation of
  policy, however such applications are encouraged to include the Api-User-Agent
  header to supply an appropriate agent."
- "Do not copy a browser's user agent for your bot, as bot-like behavior with a
  browser's user agent will be assumed malicious."

The browser sends its own genuine User-Agent, and each request comes from a user
action, so this is not a bot copying a browser's User-Agent.

**Rate limits.** From the Rate limits page, in requests per minute:
- "Unidentified: Requests with no identifying characteristics other than IP
  address: 10"
- "Requests made from a web browser by an unauthenticated user: 200"
- "User-Agent only: Unauthenticated bot requests with a compliant User-Agent
  header: 200"

The pages do not say how the gateway recognises a request as coming from "a web
browser". Inference, not documented: a request from the browser's own network code,
without cookies or page context, might be put in the 10/min tier. Even that tier is
ample for searches a user types.

Robot policy for the Action API: "If unauthenticated, keep the concurrency of your
requests to 1 at a time, and below 5 requests per second overall."

**Usage guidelines.** An operator must not "Spread Wikimedia API requests over multiple
user agents to hide excessive use by a single operator". This does not apply to
low-volume requests that users make from their own machines.

**License.** "All structured data (i.e. the main, Property, Lexeme, and EntitySchema
namespaces) is released into the public domain under Creative Commons Zero." No
attribution is legally required; naming the source is a courtesy.

**SearXNG.** Has a `wikidata` engine, shown as an infobox. It uses the SPARQL
endpoint, not wbsearchentities. Its `get_wikidata_headers()` warns that "wikidata
requires a valid general.contact_url" and builds a descriptive User-Agent.

**Verdict: usable without a key for searches the user starts.** An
`Api-User-Agent: <browser name>/<version> (<project URL>)` header is recommended,
not required. Adding it identifies the browser, so it should be a deliberate choice.

---

## 3. Stack Exchange API v2.3

URLs read:
- https://api.stackexchange.com/docs
- https://api.stackexchange.com/docs/throttle
- https://api.stackexchange.com/docs/paging
- https://api.stackexchange.com/docs/advanced-search
- https://api.stackexchange.com/docs/excerpt-search
- https://api.stackexchange.com/docs/authentication
- https://stackapps.com/help/api-authentication
- https://stackoverflow.com/legal/api-terms-of-use (stackexchange.com/legal/api-terms-of-use redirects here)
- https://stackoverflow.com/legal/terms-of-service/public
- https://stackoverflow.com/legal/acceptable-use-policy
- https://stackoverflow.com/help/licensing

**Endpoints.**
- `GET https://api.stackexchange.com/2.3/search/advanced?q=<q>&site=stackoverflow&page=<n>&pagesize=<n>&order=desc&sort=relevance`
- or `GET /2.3/search/excerpts` with the same parameters.
- Responses are JSON inside a common wrapper. "all API responses are compressed."

**Pagination.**
- "page starts at and defaults to 1, pagesize can be any value between 0 and 100 and
  defaults to 30."
- The response includes `has_more`.
- "The maximum page number that will be returned for anonymous API access (no access
  token or app key) is 25."

**Throttles.**
- "If a single IP is making more than 30 requests a second, new requests will be
  dropped."
- Without an access token, "the application shares an IP based quota with all other
  applications on that IP. This quota is based on the key being passed by the
  applications; it is the max of the daily request limit for the applications
  involved, which by default is 10,000."
- "If an application receives a response with the backoff field set, it must wait
  that many seconds before hitting the same method again."
- Keyless daily quota: the commonly reported 300 per IP per day is not stated on any
  page read. **Unverified.**

**Key.**
- "Request keys and access tokens can be used on any method to grant applications an
  increased throttle quota."
- The 2025 authentication page gives the API key row as suitable for "All"
  application types, with "Requires client secret: No", and says "You can use an API
  key when you need simple read-only access."
- The same page recommends an expiration date, and adds "Never use client secrets in
  an application that distributes the source code". That warning is about client
  secrets, not keys.
- Embedding a key in an open-source browser therefore looks permitted. Because keys
  can expire and be rotated, the browser needs a way to update the key without a
  software update.
- The two pages disagree on how to send the key. The docs page says: "Your
  application's API key or access token must be provided using the authorization
  header Authorization: Bearer {API key or access token}." The Stack Apps help page
  says: "If you are using an API key, include the query parameter key with your API
  request."

**Attribution (API terms).**
- "All Applications must ensure they visually indicate that the Stack Exchange
  Network is the source of the content provided through the API Services."
- "Applications which may in any way be indexed by search engines must adhere to all
  Attribution rules defined in the Stack Exchange Terms of Service."

A local results page is not indexed, so only the first rule applies directly.
Separately, the content itself is CC BY-SA: "Content contributed before 2011-04-08
(UTC) is distributed under the terms of CC BY-SA 2.5 … from 2011-04-08 up to but not
including 2018-05-02 … CC BY-SA 3.0 … on or after 2018-05-02 … CC BY-SA 4.0."

Showing titles or excerpts therefore needs the author name, a link to the post and
the license. **Naming only the source, as planned, is not enough** for CC BY-SA.

**Scraping clause (acceptable use policy).** "Except for what is necessary for human
interaction with the Network (such as local browser caching), you may not use, launch,
or distribute any automated system … to access any Network website or Service … for
the purpose of: Building a similar or competitive website, product, or service". The
API terms govern API use, and a search the user types is human interaction. The clause
is a residual risk, not a ban.

**Caching.** "no application should make semantically identical requests more than
once a minute."

**User-Agent.** No requirement on the docs pages read. A code sample on the help page
contains the comment "You must include the User-Agent header to use the Stack Exchange
API". A browser User-Agent satisfies that.

**SearXNG.** Has a `stackexchange` engine, used for stackoverflow, askubuntu and
superuser. It calls `/2.3/search/advanced` without a key ("require_api_key": False),
with pagesize 10.

**Verdict: usable without a key, but low-volume.** The keyless quota is unverified, and
anonymous paging stops at page 25. An embedded API key is the better option: it
appears to be permitted and is not a secret. Attribution must include author, link and
CC BY-SA license per result. No identification header is needed.

---

## 4. GitHub REST search API

URLs read:
- https://docs.github.com/en/rest/search/search?apiVersion=2022-11-28
- https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api?apiVersion=2022-11-28
- https://docs.github.com/en/rest/using-the-rest-api/getting-started-with-the-rest-api?apiVersion=2022-11-28
- https://docs.github.com/en/site-policy/github-terms/github-terms-of-service (section H)
- https://docs.github.com/en/site-policy/acceptable-use-policies/github-acceptable-use-policies

**Endpoint.**
`GET https://api.github.com/search/repositories?q=<q>&per_page=<n>&page=<n>`. Returns
JSON with `total_count`, `incomplete_results` and `items`.

**Pagination.** `per_page` "(max 100) … Default: 30", `page` "Default: 1". "the GitHub
REST API provides up to 1,000 results for each search."

**Rate limits.**
- "For unauthenticated requests, the rate limit allows you to make up to 10 requests
  per minute."
- The primary limit for unauthenticated requests is "60 requests per hour",
  "associated with the originating IP address".
- "The Search code endpoint requires you to authenticate."

**User-Agent.**
- "All API requests must include a valid User-Agent header."
- "GitHub recommends using your GitHub username, or the name of your application, for
  the User-Agent header value."
- "Requests with no User-Agent header will be rejected."

A browser User-Agent is valid, so the application name is recommended, not required.

**Terms (section H).**
- "Abuse or excessively frequent requests to GitHub via the API may result in the
  temporary or permanent suspension of your Account's access to the API."
- "You may not use the API to download data or Content from GitHub for spamming
  purposes".

The acceptable use policy says: "Scraping does not refer to the collection of
information through our API." Nothing in these pages restricts showing results inside
another client.

**Attribution and license.** No attribution requirement for API results. Repository
metadata carries no blanket license; each repository has its own.

**SearXNG.** Has a `github` engine that calls `search/repositories` without a key.
`github code` is inactive and needs a token.

**Verdict: usable without a key for searches the user starts.** The 10 searches per
minute per IP is tight on shared IPs. No identification is needed.

---

## 5. Hacker News search (Algolia)

URLs read:
- https://hn.algolia.com/api. The page is rendered by JavaScript, so its text was read
  from the page's own bundle, `/public/main-6e634771f729331a3c3c.js`.
- https://news.ycombinator.com/ (footer links)
- https://www.ycombinator.com/legal/

**Endpoints.**
- `GET http://hn.algolia.com/api/v1/search?query=...`, "Sorted by relevance, then
  points, then number of comments"
- `GET /api/v1/search_by_date?query=...`, "Sorted by date, more recent first"
- Use https. JSON with `hits`, `nbPages`, `hitsPerPage` and `page`.

**Pagination.** "The number of results and page number are available as the variables
nbPages and hitsPerPage respectively; they can be specified as arguments in requests,
allowing for more results to be requested or iteration over the available pages eg
appending to the search URL parameters like &page=2 or hitsPerPage=50." Pages start at
0.

**Rate limit.** "We are limiting the number of API requests from a single IP to 10,000
per hour."

**Key and identification.** None documented.

**Terms.**
- The API page has no terms or data license.
- The "API" link in Hacker News's own footer points to github.com/HackerNews/API, the
  Firebase item API, not to Algolia.
- Y Combinator's terms cover "the Site" and say: "you will not engage in or use any
  data mining, robots, scraping or similar data gathering or extraction methods."
  hn.algolia.com is a separate service, run by Algolia and documented for developers.
  Whether the Y Combinator terms reach it is unclear.
- No API terms or data license were found.

**SearXNG.** Has a `hackernews` engine (disabled by default) that uses this API
without a key.

**Verdict: usable without a key for searches the user starts.** No identification is
needed. The license of the returned data is undocumented.

---

## 6. arXiv API

URLs read:
- https://info.arxiv.org/help/api/index.html
- https://info.arxiv.org/help/api/tou.html
- https://info.arxiv.org/help/api/user-manual.html
- https://info.arxiv.org/help/api/basics.html
- https://export.arxiv.org/robots.txt

**Endpoint.**
`GET https://export.arxiv.org/api/query?search_query=all:<q>&start=<n>&max_results=<n>`.
The response is an Atom XML feed with OpenSearch elements. No key is needed.

**Pagination.**
- `start` (0-based) and `max_results` (default 10).
- "the maximum number of results returned from a single call ( max_results ) is
  limited to 30000 in slices of at most 2000 at a time".

**Rate limit.**
- "When using the legacy APIs (including OAI-PMH, RSS, and the arXiv API), make no
  more than one request every three seconds, and limit requests to a single
  connection at a time."
- "the following rate limits apply to all of the machines under your control as a
  whole."

The browser vendor does not control users' machines. Each user making one request per
search, and paging only on demand, stays well under the limit.

**Client applications.** The terms say you can "Provide tools and services to users
that helps them to discover or be notified about arXiv e-prints. For example: A better
search interface; A mobile app …". They also say: "Direct users to arXiv.org to
retrieve e-print content … We encourage you to link to the abstract page."

**Attribution.** "Acknowledge arXiv data usage with this statement on your product:
'Thank you to arXiv for use of its open access interoperability.'" Also: "Do not brand
your project with arXiv's names … or use associated logos, web addresses, and colors
in a manner that implies arXiv's endorsement of the project."

**Caching.** "there is no need to call the API more than once in a day for the same
query. Please cache your results. This primarily applies to production systems".

**License.** "You are free to use descriptive metadata about arXiv e-prints under the
terms of the Creative Commons Universal (CC0 1.0) Public Domain Declaration." The
e-prints themselves keep their own licenses.

**Commercial use.** "Commercial projects that utilize arXiv's APIs should review
relevant documentation first … and consider becoming an arXiv affiliate".

**robots.txt.** export.arxiv.org sends `User-agent: * Disallow: /`. That rule is for
crawlers; the API is documented on this host.

**SearXNG.** Has an `arxiv` engine on `https://export.arxiv.org/api/query`, with 10
results per page and no key.

**Verdict: usable without a key for searches the user starts.** The product needs the
acknowledgement statement somewhere (for example the about page or the source
settings). No identification is needed.

---

## 7. OpenStreetMap Nominatim

URLs read:
- https://operations.osmfoundation.org/policies/nominatim/
- https://nominatim.org/release-docs/latest/api/Search/
- https://osmfoundation.org/wiki/Licence/Attribution_Guidelines
- https://nominatim.openstreetmap.org/robots.txt

**Endpoint.**
`GET https://nominatim.openstreetmap.org/search?q=<q>&format=jsonv2&limit=<n>`.
Supports JSON, GeoJSON, GeocodeJSON and XML.

**Pagination.** There is no page parameter. "limit … Cannot be more than 40." Further
results come from `exclude_place_ids` (the XML output gives a `more_url`).

**Policy requirements.**
- "No heavy uses (an absolute maximum of 1 request per second)."
- "Provide a valid HTTP Referer or User-Agent identifying the application (stock
  User-Agents as set by http libraries will not do)."
- "Clearly display attribution as suitable for your medium."

**Use from apps.**
- "Use that is directly triggered by the end-user (for example, user searches for
  something) is ok, provided that your number of users is moderate."
- "Note that the usage limits above apply per website/application: the sum of traffic
  by all your users should not exceed the limits."
- "Apps must make sure that they can switch the service at our request at any time
  (in particular, switching should be possible without requiring a software update)."
- "If at all possible, set up a proxy and also enable caching of requests."

**Forbidden.** "Auto-complete search … you must not implement such a service on the
client side using the API." Also: "Clients sending repeatedly the same query may be
classified as faulty and blocked."

**Privacy.** "Please do not submit personal data or other confidential material to any
of our services."

**Identification.** The policy accepts only the User-Agent or the Referer; an extra
custom header does not satisfy it. A Chrome User-Agent does not identify the browser
as an application. A Referer conflicts with the no-referrer design. To comply, the
browser must send a custom User-Agent for this host only.

**Attribution and license.** "Data is provided under the ODbL license which requires to
share alike". The guidelines accept "© OpenStreetMap contributors". Responses carry
"Data © OpenStreetMap contributors, ODbL 1.0. https://osm.org/copyright".

**robots.txt.** `Disallow: /search` (for crawlers).

**SearXNG.** Has an `openstreetmap` engine that calls `/search` with
`format=jsonv2`. Paging is off.

**Verdict: not suitable as a default source; opt-in only, at most.** The 1 request per
second limit is summed over all users of the application, which a widely distributed
browser cannot guarantee. The policy also requires an identifying User-Agent or Referer
and remote switching of the endpoint. A self-hosted or commercial Nominatim instance is
the realistic option.

---

## 8. Openverse API

URLs read:
- https://api.openverse.org/v1/ (Redoc page)
- https://api.openverse.org/v1/schema/?format=json (OpenAPI document)
- https://docs.openverse.org/terms_of_service.html
- https://docs.openverse.org/api/reference/authentication_and_throttling.html
- https://api.openverse.org/robots.txt
- https://raw.githubusercontent.com/WordPress/openverse/main/api/conf/settings/rest_framework.py
  (*not byte-verified*; read through a summarising fetch)

**Endpoint.**
`GET https://api.openverse.org/v1/images/?q=<q>&page=<n>&page_size=<n>`. Audio uses
`/v1/audio/`. JSON with `result_count`, `page_count`, `page_size`, `page` and
`results`. Each result has `attribution`, `license`, `license_version`, `license_url`,
`creator` and `foreign_landing_url`.

**Key.** Optional, through OAuth2 client credentials.

**Rate limits.**
- "Anonymous requests should be sufficient for most users. Indeed,
  https://openverse.org itself operates using anonymous requests from the browser."
- "Every Openverse API response that was subject to rate-limits includes headers
  outlining the permitted and available usage. Exceeding the limit will result in
  '429: Too Many Requests' responses."
- Production anonymous limits are not published. The repository's settings file has
  environment-variable fallbacks, which do not show the deployed values.

**Pagination.**
- "pagination for anonymous users is limited, accommodating only the typical usage on
  https://openverse.org. Pagination is limited in terms of the size of individual
  pages and the total number of works visible for a query (pagination depth)."
- The default page_size is 20. No figures are given for the limits.
- "the caller should not try to access pages beyond `page_count`, or else the server
  will reject the query."

**Terms.**
- "You must not scrape the content in the Openverse catalog".
- "You must respect and comply with the terms and conditions applicable to the content
  and metadata accessible through Openverse, including by providing proper attribution
  to CC-licensed works".
- Product-level duty: "If you develop an application or other product or service using
  the Openverse API, you must prominently indicate that it was made using Openverse but
  is not endorsed or certified by Openverse."
- "Openverse reserves the right to charge fees for commercial uses of Openverse and/or
  for heavy usage".

**Attribution and license.** Each item carries its own Creative Commons license or
public-domain mark, and an attribution string such as: "'Wish You Were Here' by
The.madpix.project is licensed under CC BY-NC-SA 3.0. To view a copy of this license,
visit https://creativecommons.org/licenses/by-nc-sa/3.0/." The per-result source label
planned for the browser does not cover either the per-item license attribution or the
"made using Openverse, not endorsed" statement.

**robots.txt.** `Disallow: /v1/images/` and `/v1/audio/` (for crawlers).

**SearXNG.** Has an `openverse` engine (disabled by default), with page_size 20 and no
key. Its docstring says: "As of 09/2026: The availability of https://openverse.org/ is
poor, and queries and image requests often time out."

**Verdict: usable without a key for searches the user starts.** It requires a
prominent "made using Openverse, not endorsed" notice and the per-item license
attribution. No identification is needed. Availability is reported to be poor.

---

## 9. Internet Archive

URLs read:
- https://archive.org/help/aboutsearch.htm
- https://archive.org/advancedsearch.php
- https://archive.org/developers/index-apis.html
- https://archive.org/developers/bots.html
- https://archive.org/robots.txt
- https://archive.org/about/terms (and /about/terms.php): rendered by JavaScript, so
  the text could not be read. The Wayback copy returned 429. **The terms were not
  read.**

**Endpoint.** `GET https://archive.org/advancedsearch.php?q=<q>&fl[]=identifier&fl[]=title&fl[]=description&fl[]=mediatype&rows=<n>&page=<n>&output=json`
- Returns JSON in a Solr-style `response.docs` structure.
- The scraping API (`https://archive.org/services/search/v1/scrape`) is cursor-based
  with a "count … (minimum of 100)". It is meant for deep paging, not interactive
  search.

**Pagination.** "We limit the number of sorted paged results returnable to 10,000. …
https://archive.org/advancedsearch.php?q=…&output=json&rows=100&page=5 should be fine,
but requesting page=10000 is rejected."

**Key.** None needed for search.

**Rate limits.** No figures are published. The bots page says: "Honor 429 Too Many
Requests responses and Retry-After headers".

**Identification.** "All automated requests to archive.org must include a descriptive
User-Agent header that identifies:" the tool name and version. A search the user types
is arguably not an automated request, but the page does not address client
applications.

**Attribution and license.** No requirement on the pages read. Item metadata and
content licenses vary by item.

**robots.txt.** Only `/control/` and `/report/` are disallowed for all agents.

**SearXNG.** No Internet Archive search engine in the default settings.yml.

**Verdict: usable without a key, pending a read of the terms.** Treat a descriptive
User-Agent (or an identification header) as likely expected. Confirm the terms of use
before shipping.

---

## Summary

| Source | Endpoint and method | Key | Limits | Terms verdict | Identification | Attribution text |
|---|---|---|---|---|---|---|
| Stract | (was `POST /beta/api/search`, not verified) | n/a | n/a | Do not use: project archived 2026-04-02, domain now an unrelated company | n/a | n/a |
| Wikidata | `GET www.wikidata.org/w/api.php?action=wbsearchentities` (or `list=search`) | No | 10/min unidentified, 200/min browser (per Rate limits page); concurrency 1, under 5/s | Usable | `Api-User-Agent` recommended, not required | None required (CC0); "Wikidata" as source |
| Stack Exchange | `GET api.stackexchange.com/2.3/search/advanced` or `/search/excerpts` | Optional; embeddable key recommended | Keyless daily quota unverified (300 commonly cited); 10,000/day per IP with key; anonymous max page 25; under 30 req/s | Usable; key preferred | No | Show Stack Exchange as source, plus per-post author, link and CC BY-SA 2.5/3.0/4.0 |
| GitHub | `GET api.github.com/search/repositories` | No | 10 searches/min and 60 req/h per IP; 1,000 results max | Usable | No (app name in UA recommended) | None required |
| HN (Algolia) | `GET hn.algolia.com/api/v1/search` or `search_by_date` | No | 10,000/h per IP | Usable; no terms or license found | No | None required |
| arXiv | `GET export.arxiv.org/api/query` (Atom) | No | 1 request per 3 s, single connection | Usable | No | "Thank you to arXiv for use of its open access interoperability." |
| Nominatim | `GET nominatim.openstreetmap.org/search?format=jsonv2` | No | 1 req/s summed over all users; no autocomplete | Opt-in only at most; self-host for default | Required: identifying UA or Referer | "© OpenStreetMap contributors" (ODbL) |
| Openverse | `GET api.openverse.org/v1/images/` | Optional | Anonymous limits unpublished (headers, 429); limited page size and depth | Usable, with duties | No | Per-item license attribution, plus a prominent "made using Openverse, not endorsed by Openverse" notice |
| Internet Archive | `GET archive.org/advancedsearch.php?output=json` | No | Unpublished; honour 429 and Retry-After; 10,000 sorted results | Probably usable; terms not read | Descriptive UA expected for automated requests | None found |
