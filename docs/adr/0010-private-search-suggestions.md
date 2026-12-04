# 0010. Private search suggestions

Status: Proposed
Date: 2026-11-29

## Context

Suggestions from a search engine while the user types are useful, and they are also
the most direct leak a browser has: every keystroke typed in the address bar can reach
a third party before the user decided to search, including addresses, local paths and
text pasted by mistake. Most browsers send them by default, to the default engine, with
the engine's cookies.

Facts that shape the design:

- The built-in engines all serve suggestions in the OpenSearch suggestions format
  (`[query, [suggestions...]]`); each endpoint in `SearchEngine::suggest_template` was
  checked on 2026-11-29. Custom engines may name their own endpoint.
- A CEF request context created with an empty cache path keeps its cookies, cache and
  HSTS state in memory, and `cookieable_schemes_exclude_defaults` with an empty list
  disables cookies for every scheme. A request sent without
  `UR_FLAG_ALLOW_STORED_CREDENTIALS` neither sends nor stores cookies or HTTP
  authentication. A separate context has its own network context, so it shares no
  connections or TLS sessions with the tabs.
- Measured with the end-to-end test against a local HTTPS server: such a request
  carries only `Host`, `Connection`, `Accept` (set by the browser), `Accept-Language`,
  `User-Agent`, `Accept-Encoding` and `Sec-Fetch-Site/Mode/Dest`: no `Cookie` even after
  the server set one, no `Referer`, no `Origin`, no client hints.
- Oblivious HTTP (RFC 9458) hides the client's IP address from the server: the client
  encrypts a Binary HTTP message (RFC 9292) with HPKE (RFC 9180) to a gateway's public
  key and sends it through a relay. The relay sees the client's address but not the
  content; the gateway sees the content but not the address. It needs a relay and a
  gateway run by parties that do not collude, and a key configuration
  (`application/ohttp-keys`) that every client receives identically.

## Decision

Remote suggestions are on by default and turned off in the search settings. When on,
the browser asks the engine about what is typed only through a dedicated in-memory
request context, after strict local checks, and treats the answer as untrusted.
Oblivious HTTP is not implemented: the project owns no relay and no engine offers a
gateway. The design below is what it would take.

Shipped behaviour (`suggest.rs`, `shell/`):

- On by default, as users expect from a search box, with a note in the settings saying
  what is sent and to whom and a switch to turn them off. Local suggestions (open
  tabs, this session's history) work either way. The checks below are what keeps the
  default acceptable: addresses, paths, secrets and private sessions never leave.
- The new tab page's search box shows the same suggestions: the page asks the browser
  at `https://new-tab.invalid/suggest`, which only the browser's own new tab page in a
  tab of the profile's session gets an answer from, under the same checks.
- Input is sent only if it passes `suggest::check`: not in a private session (the
  active tab's session, `active_tab_is_private` in `shell/`; without an active tab
  nothing is sent), at most 80 characters, no control or invisible formatting characters, not
  something the address bar would open as an address, and no word that is a URL, a
  host with a path, an IP address or `localhost`, an e-mail address or `user:password@`,
  a `name:value` prefix, a local path, a `name=value` pair, a word longer than 32
  characters or a 16-character mix of letters and digits, and not mostly digits (card,
  phone or account numbers). For `keyword query` input only the query goes, to that
  keyword's engine and never to the default one, so only the query is checked.
- Requests are debounced (200 ms), superseded requests are cancelled, and a request
  still unanswered after 2.5 s is given up. Only https templates are accepted; the
  request follows no redirects, uses no cache and sends a fixed `Accept` header.
  Chromium's `User-Agent` and `Accept-Language` are left as the tabs send them: a
  User-Agent of its own would single these requests out, the engine needs the language
  to suggest in it, and the search that follows sends both from the same address
  anyway, so fixed values would hide little.
- Answers larger than 64 KiB are cancelled as they arrive. The body must be UTF-8 JSON
  shaped `[string, [string...]]`; anything else is rejected. Suggestions lose control
  and invisible formatting characters, are deduplicated, capped at seven and 100
  characters, and reach the UI as text. Choosing one opens the engine's search for it,
  never an address the engine supplied.

What this protects against:

- Network observers reading queries (TLS). They still see which engine is used, through
  DNS and the TLS server name, and the timing and size of requests.
- The engine tying suggestion requests to the user's account or other visits through
  cookies, HTTP caches, the referrer, or a connection or TLS session shared with the
  tabs.
- Accidental disclosure of typed addresses, intranet hosts, paths, credentials and
  numbers, as far as the heuristics recognise them; and anything typed in a private
  session.
- A hostile or compromised engine answer: oversized, malformed or misleading answers
  (control characters, reordering marks, markup) and suggestions that would navigate
  somewhere other than a search.

What it does not protect against:

- The engine sees the user's IP address, the text, its timing, the User-Agent and the
  `Accept-Language` list. It can join the keystrokes of one query, link them to the
  search that follows from the same address seconds later, and keep them.
- Secrets that look like ordinary words are sent like words.
- Anything that can write `settings.json` can point searches and suggestions at a server
  of its choosing (see `0003`); the settings page shows where each engine sends them.

Oblivious HTTP design (not implemented):

- The browser would encapsulate each suggestion request (a Binary HTTP GET for the
  engine's suggestion URL) to the gateway's HPKE key and POST it as `message/ohttp-req`
  to the relay through the same in-memory request context; the answer comes back as
  `message/ohttp-res` and goes through the same checks.
- It needs: a relay operator independent of the engine, under an agreement that it
  keeps no logs linking addresses to requests, with rate limiting in place of the IP
  address the engine loses; a gateway run by the engine, or by someone the user already
  trusts with queries (if the project ran it, the project would see every query); a key
  configuration shipped with the browser or fetched in a way that guarantees every user
  gets the same keys, so the gateway cannot single users out; and an HPKE and Binary
  HTTP implementation, a new dependency to evaluate under the dependency policy.
- Even then, the search itself (Enter) still goes from the user's address straight to
  the engine, which can match it to the suggestions by text and time. What OHTTP adds is
  that partial and abandoned queries are no longer tied to an address. A relay and
  gateway that collude undo it.

## Consequences

- By default nothing typed leaves the browser before Enter; users who turn suggestions
  on get them with fewer identifiers than mainstream browsers send, but not anonymously.
- The heuristics will sometimes withhold an ordinary query (for example a product code)
  and miss a secret that looks like words; both are accepted as the cost of local rules.
- Private tabs (ADR 0007) are checked through the active tab's session: a private tab
  or a tab of a private group sends nothing, whatever the setting.
- Revisit when an engine publishes an OHTTP gateway with an independent relay, or the
  project can contract a relay and an engine agrees to run a gateway; or when Encrypted
  Client Hello hides the engine's name from the network for these requests.
