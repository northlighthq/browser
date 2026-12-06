// The capabilities fixture's logic, written against the host API directly (no SDK):
// it logs every delivery it receives as one JSON line ("plugin <id> log info:
// delivery {...}"), which checks/plugin-capabilities.mjs reads, and acknowledges every
// batch of events.

let nextCall = 1;
const log = (text) => nl.log(1, text);

function send(request) {
  const call = nextCall++;
  const code = nl.send(JSON.stringify({ call, request }));
  if (code !== 0) log(`send ${request.req} refused by the host: ${code}`);
}

export function start(json) {
  const s = JSON.parse(json);
  log(`started, granted ${JSON.stringify(s.granted)}`);
}

export function handle(json) {
  const d = JSON.parse(json);
  log(`delivery ${json}`);
  if (d.d === "events") send({ req: "ack", batch: d.batch });
}
