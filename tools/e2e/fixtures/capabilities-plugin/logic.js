// The capabilities fixture's logic, written against the host API directly (no SDK):
// it logs every delivery it receives as one JSON line ("plugin <id> log info:
// delivery {...}"), which checks/plugin-capabilities.mjs reads, and acknowledges every
// batch of events. Its "apply-theme" command asks for the theme whose id is the
// selected text, and logs the call ("sent theme_apply as call <n>") so that the check
// can find the answer. It answers each message of its content script with
// "pong:<path>" in the frame it came from. It answers each address-bar input after its
// keyword or prefix with two rows: one that runs its "suggestion" command, and one that opens an
// https address; the input "list-downloads" also asks for the download list, whose
// reply it logs in pages when it is long (`logDelivery`). It answers live input with
// three scored rows; live input starting with "late " is answered only with its next
// delivery of another kind (the check toggles a grant for a `grants_changed`), so the
// check can make an answer late.

let nextCall = 1;
const log = (text) => nl.log(1, text);

function send(request) {
  const call = nextCall++;
  const code = nl.send(JSON.stringify({ call, request }));
  if (code !== 0) log(`send ${request.req} refused by the host: ${code}`);
  else if (request.req !== "ack") log(`sent ${request.req} as call ${call}`);
}

export function start(json) {
  const s = JSON.parse(json);
  log(`started, granted ${JSON.stringify(s.granted)}`);
}

// The host keeps at most 2,000 characters of a log line (`MAX_LOG_TEXT` in ipc's
// limits), and a download list can be longer: it is logged as a reply line per page,
// each with some of the downloads and `"page": [n, pages]`. Every page stays under
// this many characters.
const LOG_LINE = 1900;

/** Logs delivery `d` (`json` as received) as one line, or a download list in pages. */
function logDelivery(json, d) {
  const listed = d.d === "reply" && d.result?.ok?.res === "downloads" ? d.result.ok.downloads : null;
  if (!listed) return log(`delivery ${json}`);
  const line = (downloads, page) =>
    `delivery ${JSON.stringify({ ...d, result: { ok: { ...d.result.ok, downloads } }, page })}`;
  const pages = [[]];
  for (const item of listed) {
    const last = pages[pages.length - 1];
    if (last.length && line([...last, item], [pages.length, pages.length]).length > LOG_LINE) pages.push([item]);
    else last.push(item);
  }
  pages.forEach((downloads, i) => log(line(downloads, [i + 1, pages.length])));
}

// Live input held to be answered late: `{ input, text }`.
let held = null;

/** Its answer to live input `input`, typed as `text`. */
const liveRows = (input, text) => ({
  req: "omnibox_suggestions",
  input,
  rows: [
    { title: `Live low ${text}`, key: "suggestion", score: 10 },
    // An icon the package does not hold: the row shows the plugin's mark, its icon.png.
    { title: `Live ${text}`, detail: "Fixture live", key: "suggestion", score: 70, icon: "icons/missing.png" },
    // A PNG of the package, decoded and re-encoded by the browser.
    { title: "Live open", url: `https://example.org/?live=${encodeURIComponent(text)}`, score: 90, icon: "icons/row.png" },
  ],
});

export function handle(json) {
  const d = JSON.parse(json);
  logDelivery(json, d);
  if (held && d.d !== "omnibox_input") {
    send(liveRows(held.input, held.text));
    held = null;
  }
  if (d.d === "omnibox_input" && d.mode === "live") {
    if (d.text.startsWith("late ")) held = { input: d.input, text: d.text };
    else send(liveRows(d.input, d.text));
    return;
  }
  if (d.d === "events") send({ req: "ack", batch: d.batch });
  if (d.d === "command" && d.command === "apply-theme") {
    send({ req: "theme_apply", theme: (d.context["selection.text"] ?? "").trim() });
  }
  if (d.d === "omnibox_input" && d.text === "list-downloads") send({ req: "downloads_list" });
  if (d.d === "omnibox_input") {
    send({
      req: "omnibox_suggestions",
      input: d.input,
      rows: [
        { title: `Find ${d.text}`, detail: "Fixture detail", key: "suggestion" },
        { title: "Open the fixture site", url: `https://example.org/?q=${encodeURIComponent(d.text)}` },
      ],
    });
  }
  if (d.d === "page_message") {
    const { path } = JSON.parse(d.data);
    send({ req: "page_post", tab: d.tab, frame: d.frame, data: `pong:${path}` });
  }
}
