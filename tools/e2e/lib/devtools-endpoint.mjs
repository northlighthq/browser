// The DevTools endpoint of a browser this process started, and of no other. Several
// suites and benchmarks run on one machine at once; with a port of their own choosing
// two of them could pick the same one, and the second browser, unable to listen there,
// would leave its harness driving the first one's browser.
//
// So the browser is started with `--remote-debugging-port=0`: the kernel gives it a port
// no other program is listening on, and Chromium writes that port and the path of its
// browser target (`/devtools/browser/<id>`) to `DevToolsActivePort` in the profile it
// was started on. An endpoint counts as the browser's own only when `/json/version`
// there names that same browser target. A file left by an earlier start of the profile
// is removed before the start (`forgetEndpoint`), and a port taken over by another
// program after the browser exited names another target.

import { existsSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";

/** The switch that lets the kernel choose the DevTools port. */
export const DEVTOOLS_PORT_SWITCH = "--remote-debugging-port=0";

const FILE = "DevToolsActivePort";

/** Removes what an earlier start on `profile` left; call it before starting the browser. */
export function forgetEndpoint(profile) {
  rmSync(join(profile, FILE), { force: true });
}

/**
 * Waits until the browser started on `profile` serves DevTools, and returns its
 * `{ port, browserUrl }`. Throws when `running()` turns false first, or when no endpoint
 * that names this browser's target answers within `timeout` ms (the last reason is in
 * the message, for example a port that serves another browser).
 */
export async function ownEndpoint(profile, { timeout = 30000, running = () => true } = {}) {
  const file = join(profile, FILE);
  const end = Date.now() + timeout;
  let last = `no ${FILE} in the profile yet`;
  while (Date.now() < end) {
    if (!running()) throw new Error(`the browser started on ${profile} exited before it served DevTools`);
    if (existsSync(file)) {
      // Read again on the next round when Chromium has not finished writing it.
      const [portLine, path = ""] = readFileSync(file, "utf8").split("\n");
      const port = Number(portLine);
      if (Number.isInteger(port) && port > 0 && path.startsWith("/devtools/browser/")) {
        const browserUrl = `ws://127.0.0.1:${port}${path}`;
        try {
          const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
          if (version.webSocketDebuggerUrl === browserUrl) return { port, browserUrl };
          last = `port ${port} serves ${version.webSocketDebuggerUrl}, not ${browserUrl}`;
        } catch (e) {
          last = `port ${port}: ${e.message}`;
        }
      } else {
        last = `${FILE} holds ${JSON.stringify(portLine)} and ${JSON.stringify(path)}`;
      }
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`no DevTools endpoint of the browser started on ${profile} within ${timeout} ms: ${last}`);
}
