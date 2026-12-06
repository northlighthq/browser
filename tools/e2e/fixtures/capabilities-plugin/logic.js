// The capabilities fixture's logic, written against the host API directly (no SDK):
// it logs every delivery it receives as one JSON line ("plugin <id> log info:
// delivery {...}"), which checks/plugin-capabilities.mjs reads, and acknowledges every
// batch of events. Its "apply-theme" command asks for the theme whose id is the
// selected text, and logs the call ("sent theme_apply as call <n>") so that the check
// can find the answer. It answers each message of its content script with
// "pong:<path>" in the frame it came from. It answers each address-bar input after its
// keyword with two rows: one that runs its "suggestion" command, and one that opens an
// https address; the input "list-downloads" also asks for the download list, whose
// reply it logs like every delivery.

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

export function handle(json) {
  const d = JSON.parse(json);
  log(`delivery ${json}`);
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
