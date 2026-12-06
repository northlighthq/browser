"""Metasearch spike: reads the outcomes and bodies `run.mjs` saved and writes a summary.

Per engine: how its answers ended (results, block or challenge, error, no answer),
latency, how many results each answer held, whether the links lead straight to the
target, ads, hit@10 against the hand-written expectations below, and the results no
other engine returned (unique contribution). Standard library only; the bodies are
untrusted and only parsed.

    python3 -I tools/spike-metasearch/analyze.py <pass dir>... > summary.json
"""

import glob
import html.parser
import json
import os
import re
import statistics
import sys
import urllib.parse

# Written by hand before the run from what each query asks for. A result answers the
# query when its host (lowercased, without `www.`) equals the expected host, or ends
# with it after a dot where the entry starts with `*.`, and its path is the expected
# path or lies below it (case ignored). `blog.rust-lang.org` therefore does not answer
# "rust-lang.org", nor `wiki/eiffel_tower_(paris,_texas)` "wiki/eiffel_tower".
EXPECTED = [
    ["rust-lang.org"],
    ["en.wikipedia.org/wiki/eiffel_tower", "toureiffel.paris"],
    ["docs.python.org"],
    ["docs.kernel.org", "kernel.org/doc"],
    ["mozilla.org"],
    ["en.wikipedia.org/wiki/photosynthesis"],
    ["openstreetmap.org"],
    ["debian.org"],
    ["*.wikipedia.org/wiki/tortilla_de_patatas", "*.wikipedia.org/wiki/spanish_omelette"],
    ["*.wikipedia.org/wiki/marie_curie", "nobelprize.org"],
    ["sqlite.org/foreignkeys.html"],
    ["*.wikipedia.org/wiki/tcp_congestion_control", "rfc-editor.org/rfc/rfc5681",
     "datatracker.ietf.org/doc/html/rfc5681", "rfc-editor.org/rfc/rfc9293"],
    ["gnu.org/software/emacs/manual"],
]


def answers(expected, url, host_only=False):
    """Whether the normalized `url` answers one expected entry (see EXPECTED)."""
    host, _, path = url.partition("/")
    want, _, want_path = expected.partition("/")
    if want.startswith("*."):
        host_ok = host == want[2:] or host.endswith(want[1:])
    else:
        host_ok = host == want
    if host_only:
        return host_ok
    path_ok = not want_path or path == want_path or path.startswith(want_path + "/")
    return host_ok and path_ok


# Text that marks a challenge or block page served with status 200.
CHALLENGES = ["Captcha", "Verifying your request", "Just a moment", "showcaptcha", "anomaly-modal"]


def norm(url):
    url = url.strip().lower()
    url = re.sub(r"^https?://", "", url)
    url = re.sub(r"^www\.", "", url)
    url = url.split("#")[0]
    return url.rstrip("/")


class Tree(html.parser.HTMLParser):
    """Start tags with their attributes and the text inside each, in document order."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.elements = []
        self.open = []

    def handle_starttag(self, tag, attrs):
        el = {"tag": tag, "attrs": dict(attrs), "text": []}
        self.elements.append(el)
        if tag not in ("img", "br", "meta", "link", "input", "hr", "source"):
            self.open.append(el)

    def handle_endtag(self, tag):
        for i in range(len(self.open) - 1, -1, -1):
            if self.open[i]["tag"] == tag:
                del self.open[i:]
                break

    def handle_data(self, data):
        for el in self.open:
            el["text"].append(data)


def tree(body):
    t = Tree()
    t.feed(body)
    return t.elements


def text(el):
    return re.sub(r"\s+", " ", "".join(el["text"])).strip()


def classes(el):
    return el["attrs"].get("class", "").split()


def parse_ddg(body):
    out, ads = [], 0
    in_ad = False
    for el in tree(body):
        if el["tag"] == "div" and "result" in classes(el):
            in_ad = "result--ad" in classes(el)
        if el["tag"] == "a" and ("result__a" in classes(el) or "result-link" in classes(el)):
            if in_ad:
                ads += 1
                continue
            href = el["attrs"].get("href", "")
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(href).query)
            target = q.get("uddg", [None])[0]
            out.append({"url": target or href, "title": text(el), "wrapped": "uddg" in href, "direct": bool(target)})
    return out, ads


def parse_brave(body):
    out = []
    els = tree(body)
    for i, el in enumerate(els):
        if el["tag"] == "div" and "snippet" in classes(el) and el["attrs"].get("data-type") == "web":
            link = next((e for e in els[i + 1:i + 40] if e["tag"] == "a"), None)
            cite = next((e for e in els[i + 1:i + 60] if e["tag"] == "cite"), None)
            title = next((e for e in els[i + 1:i + 60] if "title" in classes(e)), None)
            if not link:
                continue
            href = link["attrs"].get("href", "")
            host = text(cite).replace("https://", "").split(" ")[0] if cite else ""
            out.append({"url": href if href.startswith("http") else host, "title": text(title) if title else "",
                        "wrapped": href.startswith("/go/"), "direct": href.startswith("http")})
    return out, body.count('data-type="ad"')


def parse_json(engine, body):
    data = json.loads(body)
    if engine == "wikipedia":
        items = data["query"]["search"]
        return [{"url": "https://en.wikipedia.org/wiki/" + urllib.parse.quote(i["title"].replace(" ", "_")),
                 "title": i["title"], "wrapped": False, "direct": True} for i in items], 0
    if engine == "mwmbl":
        return [{"url": i["url"], "title": "".join(p["value"] for p in i["title"]), "wrapped": False, "direct": True}
                for i in data], 0
    if engine == "marginalia":
        return [{"url": i["url"], "title": i["title"], "wrapped": False, "direct": True} for i in data["results"]], 0
    if engine == "wiby":
        return [{"url": i["URL"], "title": i["Title"], "wrapped": False, "direct": True} for i in data], 0
    raise ValueError(engine)


def outcome(engine, record, body):
    """(state, results, ads) for one request."""
    if not record["ok"]:
        return "error: " + record["error"], [], 0
    status = record["status"]
    if status in (301, 302, 303, 307, 308):
        loc = record.get("location") or ""
        return ("challenge" if "captcha" in loc else "redirect") + f" {status}", [], 0
    if status != 200:
        return f"http {status}", [], 0
    if engine in ("wikipedia", "mwmbl", "marginalia", "wiby"):
        results, ads = parse_json(engine, body)
    else:
        head = body[:20000]
        if any(c in head for c in CHALLENGES):
            return "challenge 200", [], 0
        if engine.startswith("ddg"):
            results, ads = parse_ddg(body)
        elif engine == "brave":
            results, ads = parse_brave(body)
        else:
            return "not parsed", [], 0
    return ("results" if results else "empty"), results, ads


def main(dirs):
    rows = []
    for d in dirs:
        ledger = json.load(open(os.path.join(d, "ledger.json")))
        for job in ledger["jobs"]:
            if job["engine"] == "echo":
                continue
            base = os.path.join(d, "bodies", job["id"])
            if not os.path.exists(base + ".json"):
                rows.append({**job, "state": "no answer before the run ended", "results": [], "ads": 0, "ms": None})
                continue
            record = json.load(open(base + ".json"))
            body = open(base + ".body", encoding="utf-8", errors="replace").read()
            state, results, ads = outcome(job["engine"], record, body)
            rows.append({**job, "state": state, "results": results[:10], "ads": ads, "ms": record["ms_total"],
                         "status": record.get("status"), "bytes": record["bytes"]})

    # Unique contribution: first-page web results of an engine that no other engine
    # returned for the same query (by address; Brave's hidden addresses cannot count).
    by_query = {}
    for r in rows:
        if r["kind"] == "web" and r["state"] == "results":
            by_query.setdefault(r["qi"], {})[r["engine"]] = {norm(x["url"]) for x in r["results"] if x["direct"]}

    summary = {}
    for engine in dict.fromkeys(r["engine"] for r in rows):
        mine = [r for r in rows if r["engine"] == engine]
        states = {}
        for r in mine:
            states[r["state"]] = states.get(r["state"], 0) + 1
        answered = [r for r in mine if r["state"] in ("results", "empty")]
        ms = [r["ms"] for r in answered]
        web = [r for r in answered if r["kind"] == "web"]
        hits = []
        for r in web:
            expect = EXPECTED[r["qi"]]
            urls = [norm(x["url"]) for x in r["results"]]
            hits.append(any(answers(e, u, engine == "brave") for e in expect for u in urls))
        unique = []
        for r in web:
            others = set().union(*[v for k, v in by_query.get(r["qi"], {}).items() if k != engine])
            mine_urls = by_query.get(r["qi"], {}).get(engine, set())
            unique.append(len(mine_urls - others))
        results = [x for r in answered for x in r["results"]]
        summary[engine] = {
            "requests": len(mine),
            "outcomes": states,
            "latency_ms_median": statistics.median(ms) if ms else None,
            "latency_ms_max": max(ms) if ms else None,
            "results_per_answer_median": statistics.median([len(r["results"]) for r in answered]) if answered else None,
            "links_direct": sum(x["direct"] for x in results),
            "links_wrapped_recoverable": sum(x["wrapped"] and x["direct"] for x in results),
            "links_opaque": sum(not x["direct"] for x in results),
            "ads_removed": sum(r["ads"] for r in answered),
            "web_queries_answered": len(web),
            "hit_at_10": f"{sum(hits)}/{len(web)}" if web else None,
            "hit_at_10_note": "host only (the path of an expectation is ignored): result addresses are hidden" if engine == "brave" else None,
            "unique_results_per_query_median": statistics.median(unique) if unique else None,
        }
    per_request = [{k: r.get(k) for k in ("id", "engine", "kind", "qi", "set", "state", "status", "ms", "bytes")}
                   | {"results": len(r["results"])} for r in rows]
    json.dump({"expected": EXPECTED, "engines": summary, "requests": per_request}, sys.stdout, indent=1)


if __name__ == "__main__":
    main(sys.argv[1:])
