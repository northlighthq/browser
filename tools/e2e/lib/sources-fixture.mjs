// Stand-ins for the sources Search's card asks (crates/metasearch/src/card.rs), served
// by the HTTPS fixture under their hosts (lib/harness.mjs maps them), so that no check
// reaches the real APIs. Each answers with the crate's own hand-written fixture
// (crates/metasearch/fixtures/card/), after a delay of its own, so the card's sources
// fill one after another as they would over a network.
//
// A query containing "source failure" gets GitHub's answer when its limit for searches
// without an account is used up (HTTP 403). Any other path on these hosts (an article a
// card links to) gets a small page of its own.

import { readFileSync } from "node:fs";

/** Every request to the sources' hosts: host, path and query. */
export const sourcesLog = [];

const FIXTURES = new URL("../../../crates/metasearch/fixtures/card/", import.meta.url);

/** The sources' hosts, as `--host-resolver-rules` patterns. */
export const SOURCE_HOSTS = ["*.wikipedia.org", "www.wikidata.org", "api.stackexchange.com", "api.github.com", "hn.algolia.com"];

const SOURCES = [
  { host: /^[a-z]{2,3}\.wikipedia\.org$/, path: "/w/api.php", file: "wikipedia.json", delayMs: 250 },
  { host: /^www\.wikidata\.org$/, path: "/w/api.php", file: "wikidata.json", delayMs: 450 },
  { host: /^api\.stackexchange\.com$/, path: "/2.3/search/advanced", file: "stackoverflow.json", delayMs: 700 },
  { host: /^api\.github\.com$/, path: "/search/repositories", file: "github.json", delayMs: 1000 },
  { host: /^hn\.algolia\.com$/, path: "/api/v1/search", file: "hackernews.json", delayMs: 1400 },
];

/** The longest a source of the stand-ins takes to answer. */
export const SLOWEST_SOURCE_MS = Math.max(...SOURCES.map((s) => s.delayMs));

/** Answers `req` if it is for one of the sources' hosts; false otherwise. */
export function sourcesAnswer(req, res, url) {
  const host = (req.headers.host ?? "").split(":")[0];
  const source = SOURCES.find((s) => s.host.test(host));
  if (!source) return false;
  sourcesLog.push({ host, path: url.pathname, query: url.search });
  if (url.pathname !== source.path) {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8", "content-security-policy": "default-src 'none'" });
    res.end(`<!doctype html><title>${host} stand-in</title><p>A page of ${host}.`);
    return true;
  }
  const query = [...url.searchParams.values()].join(" ");
  setTimeout(() => {
    if (source.file === "github.json" && query.includes("source failure")) {
      res.writeHead(403, { "content-type": "application/json" });
      res.end(JSON.stringify({ message: "API rate limit exceeded" }));
      return;
    }
    res.writeHead(200, { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" });
    res.end(readFileSync(new URL(source.file, FIXTURES)));
  }, source.delayMs);
  return true;
}
