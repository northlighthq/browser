# Spike: a metasearch engine inside the browser

Date: 2026-12-06. Status: evidence for a decision, not a design. Harness in
`tools/spike-metasearch/`, measurements in `results/metasearch-spike-2026-12-06/`, terms
of use and robots.txt of every candidate in `docs/spikes/metasearch-terms.md`.

## Question

Can the browser itself, with no server of the project in between, send the user's query
to several search engines, merge their first pages and show them on a page of its own?
The requests would go through Chromium's network stack in a request context of their
own (no cookies, nothing on disk, the user's proxy, Chrome's TLS fingerprint). Which
engines answer such a request from an ordinary residential address without a block,
captcha or consent wall; how fast; how good the results are; how parseable; and what
their terms say about it.

## Verdict

**Stop before building: no default engine set exists that works, is allowed and links
straight to its results.** Several engines answer, and one of them (DuckDuckGo) answers
well, but each fails at least one of three conditions:

- it answers the browser's request without a challenge;
- its terms allow what the feature does with the answer;
- its result links lead straight to the target, so that the engine does not learn
  which results the user opens.

| Engine | Answers | Terms | Direct links | Quality (hit@10) |
|---|---|---|---|---|
| DuckDuckGo (`html.`) | yes, 15/15 | no clause on automated access, but the acceptable use policy forbids "display any portion of the services within another service" | yes, after unwrapping `uddg` | 13/13 |
| Brave Search | yes, 15/15 | site terms silent on automation; robots.txt disallows `/search`; the API needs each user's own paid key | **no**: every link is an opaque `/go/v1/` redirect | 12/13 (host only) |
| Mwmbl | yes, 13/13 | forbids "scraping, excessive automated queries"; endpoint undocumented | yes | 9/13 |
| Wikipedia | yes, 15/15 | official API, no key; asks for an identifying `User-Agent` or `Api-User-Agent` | yes | 5/13 (articles only) |
| Marginalia | 2/13 (504 after 60 s) | `public` key is for experiments, shared by all users | yes | 1/2 |
| Wiby | yes, 4/4 | not checked | yes | 0/4 |
| Mojeek | **no**: captcha, also in an ordinary tab | forbids "any automated means" and scraping | - | - |
| Startpage | **no**: proof-of-work challenge | forbids automated means | - | - |
| Qwant, Yandex, Ecosia | **no**: 403 or captcha | forbid it or reserve the right to | - | - |

Google and Bing were not queried (their terms forbid it and a block would hit the
user's own searches from the same address); they remain candidates for a later opt-in
only, under the same terms problem.

## Findings

1. **Blocks are about the address or the client, not the request's shape.** Every
   engine gave the same outcome to the fetch path's own headers (set A) and to a set
   with Chrome's client hints, `Sec-GPC` and `Upgrade-Insecure-Requests` added (set B).
   Mojeek showed its captcha to an ordinary tab on a fresh profile as well. A
   cookieless context cannot keep the cookie a solved challenge leaves, so an engine
   that challenges new clients challenges every search.
2. **DuckDuckGo's HTML endpoint is the only general web engine that works and keeps
   links recoverable.** Ten results per page, one ad marked `result--ad`, every link
   wrapped in `//duckduckgo.com/l/?uddg=<target>`. Its terms are the obstacle: the
   acceptable use policy's display clause, and the partnerships page, which welcomes a
   browser integration that shows DuckDuckGo's own page full screen with its branding
   and asks for nothing that embeds or strips it. Whether a results page of the browser
   that draws DuckDuckGo's results is "display ... within another service" is a reading
   only DuckDuckGo can settle; the conservative reading is that it is.
3. **Brave Search hides every target.** The first page is server-rendered (about 300 KB)
   and parses, but each result's link and the `url` field of its embedded data are
   `/go/v1/<token>` redirects. Learning a target means asking Brave, which tells it which
   results the user opens (on click) or every result (in the background). That is the
   click tracking the feature exists to remove.
4. **The independent indexes work but are small or unreliable.** Mwmbl answered every
   query (median 814 ms, up to 3.4 s) and found the expected page for 9 of 13. Marginalia's
   shared `public` key mostly ran into gateway timeouts. Wiby answered quickly with
   small-web pages that matched none of the expected answers.
5. **Latency fits streaming.** The engines that answered took 0.3-1.0 s at the median and
   up to 3.4 s, so a page that shows each engine's results as they arrive is useful; a
   per-engine timeout of about 4 s would have cut nothing that answered.
6. **Parsing is easy where it works at all.** DuckDuckGo's markup has stable class names
   (`result__a`, `result__snippet`, `result--ad`). Wikipedia, Mwmbl, Marginalia and Wiby
   answer JSON. Brave's markup is generated by Svelte with hashed class names, so it
   would break more often.
7. **The fetch path does not send `Sec-GPC`.** Tabs send `Sec-GPC: 1`; requests made
   through `navigation::fetch` (today: search suggestions, marketplaces, the upload menu)
   do not, and they say `Sec-Fetch-Site: same-origin`, which a request the browser makes
   on its own behalf is not. Chromium replaces `Sec-Fetch-Site` and `Sec-Fetch-Dest` set on
   such a request and drops `Sec-Fetch-User`; `Sec-GPC` and the client hints can be set.
8. **Licences.** Wikipedia's snippets are CC BY-SA 4.0; Mwmbl's and Marginalia's data
   are CC BY-NC-SA. A results page that shows them needs attribution and, for the NC
   ones, a non-commercial use.

## Options

1. **Defaults only from sources whose terms allow it**: Wikipedia, and Mwmbl after asking
   its maintainers. DuckDuckGo, Brave and others would be opt-ins whose card shows what
   their terms say. Weakest coverage: on this query list, the two together found the
   expected page for 11 of 13 queries (Wikipedia adds the Spanish omelette and the Eiffel
   Tower articles), but Mwmbl's index is small and its answers took up to 3.4 s.
2. **The same with DuckDuckGo on by default.** Best quality measured (13/13), but it
   rests on reading DuckDuckGo's display clause as not covering this, against the
   conservative reading.
3. **Engines with the user's own API key** (Brave Search API, Mojeek API), opt-in. The
   keys cost money after a monthly credit, and whether a personal key fits Brave's
   requirement that every end user be bound by a written agreement is unverified.
4. **Ask DuckDuckGo, Mwmbl and Marginalia for permission first** (contacts in
   `metasearch-terms.md`), and build once at least one general web engine agrees.
5. **Do not build the feature now.**

Recommendation: option 4, with option 1 as what ships if the answers are slow: ask
DuckDuckGo (the only general engine that works and keeps links recoverable) and Mwmbl
and Marginalia now. The fetching, merging, results page and settings do not depend on
which engines are chosen, so a positive answer changes only the default set.

## Not measured

- Engines' behaviour under the volume of many users of the browser: every request
  here came from one address, at a low rate.
- Whether blocks appear later: the spike ran once, on one network.
- News, images and other categories: Brave's news page was fetched once and not
  parsed (its links are opaque too); the other working engines have no category
  endpoints, so only web search is supported by evidence.
- Second pages: DuckDuckGo answered a GET with `s=10&dc=11` and Wikipedia with
  `sroffset=10`; whether those pages continue the first ones was not checked.
