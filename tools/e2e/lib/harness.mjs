// Harness of the end-to-end suite: launches the browser on a throwaway profile (on a
// display of its own when Xvfb is installed), connects to its UI page and to the surface
// over DevTools, and runs the checks one after another with a time limit each.
//
// Checks are declared with `check` in the modules of checks/ and run in the order the
// entry point (smoke.mjs) lists them. They share one browser, so a check sees what the
// checks before it left; each module says what it relies on.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { filterListSource, githubHosts, origin, redirectFrom, redirectLanding, scriptletSource, secure, seedProfile, spki, sponsorApi, sponsorVideoHost, startFixtures, stopFixtures, uploadHost } from "./fixtures.mjs";
import { portalBus, portalBusMissing, startPortalBus, stopPortalBus } from "./portal.mjs";
import { SOURCE_HOSTS } from "./sources-fixture.mjs";
import { DEVTOOLS_PORT_SWITCH, forgetEndpoint, ownEndpoint } from "./devtools-endpoint.mjs";

export const binary = resolve(process.argv[2] ?? "target/debug/browser");
/**
 * The DevTools port of the browser this suite started, set at every start once the
 * browser proved it is that one (lib/devtools-endpoint.mjs).
 */
export let devtoolsPort = null;
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** Longest a DevTools call or event wait may take, in ms. */
export const CALL_TIMEOUT_MS = 15000;
/** Longest a check may take, in ms; above the slowest one (the ad engine's 20 s start). */
export const CHECK_TIMEOUT_MS = 90000;

// ---------------------------------------------------------------- browser
export const windows = process.platform === "win32";
/** The unpacked plugin every launch loads: logs its deliveries, acknowledges every batch. */
export const pluginFixture = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/plugin");
export const pluginId = "org.example.e2e.events";
/** The unpacked plugin with one logic widget (checks/widgets.mjs), loaded on every launch. */
export const widgetPluginFixture = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/widget-plugin");
export const widgetPluginId = "org.example.e2e.widget";
/** The unpacked plugin that sends fixed requests after every delivery (checks/plugin-requests.mjs). */
export const requestsFixture = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/plugin-requests");
export const requestsPluginId = "org.example.e2e.requests";
/** The unpacked plugin with menu entries, filter lists, rules, scripts and themes
 * (checks/plugin-capabilities.mjs); it logs every delivery. */
export const capabilitiesFixture = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/capabilities-plugin");
export const capabilitiesPluginId = "org.example.e2e.capabilities";
/** The plugin that replaces the new tab page and offers a widget for its grid. */
export const newTabFixture = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/newtab-plugin");
export const newTabPluginId = "org.example.e2e.newtab";
/** The throwaway profile, set by `launch`. */
export let profile = null;
// On Windows the browser saves to the user's Downloads known folder, which no environment
// variable redirects; the test then uses that folder and removes only what it downloaded.
export let downloads = null;
export let downloadsBefore = null;
/**
 * The home the importer looks for other browsers in (`--import-sources-home`), set by
 * `launch`; checks/import.mjs writes fixture profiles into it. Never the user's home.
 */
export let importHome = null;

// A display of the browser's own (see the header). Returns the environment and switches
// for the browser, and the server process to stop at the end.
export const findProgram = (name) => {
  try {
    return execFileSync("which", [name], { encoding: "utf8" }).trim() || null;
  } catch {
    return null;
  }
};
/**
 * A tool of plugin authors or marketplace maintainers (`devkit` from uqlock/devkit,
 * `marketmaker` from uqlock/marketmaker), which the plugin checks sign packages and
 * marketplaces with: the binary BROWSER_E2E_DEVKIT or BROWSER_E2E_MARKETMAKER names,
 * otherwise the one on PATH. Throws, saying how to install it, when there is none, so
 * only the checks that need it fail.
 */
export const authorTool = (name) => {
  const variable = `BROWSER_E2E_${name.toUpperCase()}`;
  const path = process.env[variable] || findProgram(name);
  if (!path) {
    throw new Error(`${name} is not installed: run cargo install --locked --git https://github.com/uqlock/${name}, or set ${variable} to a built ${name}`);
  }
  return path;
};
async function isolatedDisplay() {
  if (windows || process.platform !== "linux" || process.env.BROWSER_E2E_DISPLAY === "shared") return null;
  if (!findProgram("Xvfb")) return null;
  for (let n = 90 + (process.pid % 50); n < 190; n++) {
    if (existsSync(`/tmp/.X11-unix/X${n}`) || existsSync(`/tmp/.X${n}-lock`)) continue;
    const server = spawn("Xvfb", [`:${n}`, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], { stdio: "ignore" });
    const ready = await waitFor("Xvfb", () => existsSync(`/tmp/.X11-unix/X${n}`), 5000).catch(() => false);
    if (ready) {
      return { name: `Xvfb :${n}`, server, env: { DISPLAY: `:${n}`, WAYLAND_DISPLAY: undefined }, args: ["--ozone-platform=x11"] };
    }
    server.kill("SIGTERM");
    return null;
  }
  return null;
}
/** The browser's own display, or null on the shared desktop. */
export let display = null;
export let child = null;
/** Everything the browser wrote to stderr so far. */
export let stderr = "";
/** Resolves with the browser's exit code and signal. */
export let exited = null;
export let launchedAt = null;

/** Starts the fixtures, seeds a throwaway profile and launches the browser on it. */
async function launch() {
  await startFixtures();
  profile = mkdtempSync(join(tmpdir(), "browser-e2e-"));
  seedProfile(profile);
  downloads = windows ? join(homedir(), "Downloads") : mkdtempSync(join(tmpdir(), "browser-e2e-downloads-"));
  downloadsBefore = new Set(existsSync(downloads) ? readdirSync(downloads) : []);
  importHome = mkdtempSync(join(tmpdir(), "browser-e2e-import-"));
  display = await isolatedDisplay();
  if (!windows) {
    await startPortalBus();
    if (portalBusMissing) console.log(`portal bus: none (${portalBusMissing}); file choosers find no portal`);
  }
  if (display) {
    console.log(`display: ${display.name}`);
  } else if (!windows) {
    console.log("display: shared desktop (Xvfb is not installed or BROWSER_E2E_DISPLAY=shared); "
      + "the clipboard checks use the desktop's clipboard and restore only its text");
  }
  spawnBrowser(`${origin}/one.html`);
}

/**
 * Starts the browser on `profile` with the suite's switches and `extra` ones, opening
 * `url`; `more` are further addresses after it, `env` environment variables over the
 * suite's.
 */
function spawnBrowser(url, extra = [], more = [], env = {}) {
  const childEnv = { ...process.env, LD_LIBRARY_PATH: dirname(binary), XDG_DOWNLOAD_DIR: downloads, ...display?.env, ...env };
  for (const [k, v] of Object.entries(childEnv)) if (v === undefined) delete childEnv[k];
  forgetEndpoint(profile);
  devtoolsPort = null;
  child = spawn(
    binary,
    [
      `--user-data-dir=${profile}`,
      DEVTOOLS_PORT_SWITCH,
      "--log-events",
      // The TPM access card is checked against a simulated system: a user outside group
      // tss and a fake in place of pkexec, so no administrator command ever runs.
      "--simulate-missing-tpm-access",
      // Other browsers' profiles are fixtures in a home of their own (checks/import.mjs),
      // never the user's, and the system keyring is never asked.
      `--import-sources-home=${importHome}`,
      // The fixture plugins (checks/plugins.mjs, checks/widgets.mjs,
      // checks/plugin-requests.mjs, checks/plugin-capabilities.mjs, checks/newtab.mjs);
      // plugin hosts exist on Linux only.
      ...(windows
        ? []
        : [
          `--load-plugin=${pluginFixture}`,
          `--load-plugin=${widgetPluginFixture}`,
          `--load-plugin=${requestsFixture}`,
          `--load-plugin=${capabilitiesFixture}`,
          `--load-plugin=${newTabFixture}`,
        ]),
      // A camera and a microphone made up by Chromium, so the media permission checks
      // never touch the machine's devices. It replaces the devices only: every request
      // still goes through the browser's permission prompt.
      "--use-fake-device-for-media-stream",
      // File choosers ask the portal on a bus of the test's own, never the desktop's
      // (lib/portal.mjs); Linux only.
      ...(windows ? [] : [`--portal-bus=${portalBus}`]),
      // SponsorBlock asks the fake server and treats its host as YouTube
      // (checks/sponsorblock.mjs); never the real API.
      `--sponsorblock-api=${sponsorApi}`,
      `--sponsorblock-video-host=${sponsorVideoHost}`,
      ...(spki ? [`--ignore-certificate-errors-spki-list=${spki}`] : []),
      // The Chrome Web Store's host is the HTTPS fixture, so its pages get Chromium's
      // store bindings without the network (checks/security.mjs); so is the host the
      // upload menu's links name (checks/files.mjs). The capabilities fixture's redirect
      // goes from a site of the HTTP fixture to a fixed https address of the HTTPS one
      // (checks/plugin-capabilities.mjs). DuckDuckGo's hosts are the HTTPS fixture too,
      // so no search of any check reaches the real DuckDuckGo (lib/ddg-fixture.mjs), and
      // so are the hosts of the sources Search's card asks (lib/sources-fixture.mjs).
      // GitHub's raw-file, release and asset hosts are the HTTPS fixture as well, for
      // a marketplace whose packages are release assets (checks/marketplaces.mjs).
      ...(secure ? [`--host-resolver-rules=MAP duckduckgo.com ${new URL(secure).host}, MAP html.duckduckgo.com ${new URL(secure).host}, ${SOURCE_HOSTS.map((h) => `MAP ${h} ${new URL(secure).host}`).join(", ")},MAP chromewebstore.google.com ${new URL(secure).host}, MAP ${uploadHost} ${new URL(secure).host}, MAP ${redirectFrom} ${new URL(origin).host}, MAP ${new URL(redirectLanding).hostname} ${new URL(secure).host}, ${githubHosts.map((h) => `MAP ${h} ${new URL(secure).host}`).join(", ")}`] : []),
      // Scriptlets come from the fixture server, never uBlock Origin's repository
      // (checks/shield.mjs); downloaded only once they are turned on.
      `--test-scriptlet-resources=${scriptletSource}`,
      // Filter lists that are downloaded come from the fixture server too: uBlock
      // Origin's lists are, once scriptlets are on (checks/shield.mjs).
      `--test-filter-lists=${filterListSource}`,
      ...(display?.args ?? []),
      ...extra,
      url,
      ...more,
    ],
    { env: childEnv, stdio: ["ignore", "ignore", "pipe"] },
  );
  child.stderr.on("data", (d) => { stderr += d; });
  exited = new Promise((r) => child.on("exit", (code, signal) => r({ code, signal })));
  launchedAt = Date.now();
}

/** Connects to the UI page and to the surface of the running browser. */
async function connect() {
  const started = child;
  devtoolsPort = (await ownEndpoint(profile, { running: () => started.exitCode === null && started.signalCode === null })).port;
  const uiTarget = await waitFor("UI target", async () => (await targets()).find((t) => t.title === "Browser UI"), 20000);
  ui = new Session(uiTarget.webSocketDebuggerUrl);
  // The surface menus are drawn on: opened once, when the UI page is ready.
  const surfaceTarget = await waitFor("surface target", async () => (await targets()).find((t) => t.title === "Browser surface"));
  surf = new Session(surfaceTarget.webSocketDebuggerUrl);
  await dismissKeyboardLockNotice();
}

/**
 * The notice a stock libcef shows at every start (`shell::fullscreen`), as the first
 * start showed it; `null` with the patched libcef or before the first start.
 */
export let keyboardLockNotice = null;

/**
 * With a stock libcef, waits for the window's notice that pages can lock the keyboard
 * and dismisses it, so that checks waiting for a notice of their own do not take it for
 * theirs.
 */
async function dismissKeyboardLockNotice() {
  if (!stderr.includes(STOCK_LIBCEF.keyboardLock)) return;
  const notice = await waitFor("the keyboard lock notice", async () =>
    (await uiState()).notices.find((n) => n.text.includes("lock the keyboard")) ?? null,
  );
  keyboardLockNotice ??= notice.text;
  await command({ cmd: "dismiss_notice", id: notice.id });
}

/**
 * Whether queued browser message `n` (`UiState::notices`) matches `match`: text it
 * includes, a regular expression its text matches, or `{ topic }`.
 */
const noticeMatches = (n, match) =>
  typeof match === "string" ? n.text.includes(match) : match instanceof RegExp ? match.test(n.text) : n.topic === match.topic;

/**
 * The browser's queued message that matches `match` (see `noticeMatches`), or `null`.
 * Messages queue until dismissed, so a check looks for its own instead of reading
 * whichever is shown first, and dismisses it by id.
 */
export async function noticeMatching(match) {
  return (await uiState()).notices.find((n) => noticeMatches(n, match)) ?? null;
}

/** Dismisses every queued browser message that matches `match`. */
export async function dismissNotices(match) {
  for (const n of (await uiState()).notices) {
    if (noticeMatches(n, match)) await command({ cmd: "dismiss_notice", id: n.id });
  }
}

/**
 * Starts the browser again on the same profile after it exited, as a user does after
 * quitting, opening `url` with the suite's switches and `extra` ones, and connects to
 * it; `more` are further addresses after `url`, `env` environment variables over the
 * suite's. Its standard error is appended to `stderr`.
 *
 * The suite's start opens a DevTools port, so its first address, if it is an http or
 * https one, opens directly in the first tab (`security::relaunch::first_start`); every
 * other address is a link from another program and follows the "Links from other
 * programs" setting.
 */
export async function relaunch(url, extra = [], more = [], env = {}) {
  if (child.exitCode === null && child.signalCode === null) throw new Error("the browser is still running");
  ui?.close();
  surf?.close();
  spawnBrowser(url, extra, more, env);
  await connect();
}

/**
 * Makes `path` the profile the next launch uses, and returns the one used so far: for
 * checks that start the browser on a second throwaway profile and come back.
 */
export function useProfile(path) {
  const before = profile;
  profile = path;
  return before;
}

export async function allTargets() {
  const res = await fetch(`http://127.0.0.1:${devtoolsPort}/json/list`);
  return res.json();
}

export async function targets() {
  return (await allTargets()).filter((t) => t.type === "page");
}

/**
 * A DevTools session for the one shown document among the targets `matches` selects.
 * Several tabs can show the same address (a background tab, another workspace), and
 * /json/list orders targets by their last activity, so the first match may be a hidden
 * tab. Waits until exactly one match is visible; a page that does not answer in time
 * (a frozen tab) counts as hidden.
 */
export const shownTarget = (what, matches) => waitFor(what, async () => {
  const shown = [];
  for (const target of (await allTargets()).filter(matches)) {
    const session = new Session(target.webSocketDebuggerUrl);
    const visible = await Promise.race([session.eval("document.visibilityState === 'visible'"), sleep(1000).then(() => false)])
      .catch(() => false);
    if (visible) shown.push(session);
    else session.close();
  }
  if (shown.length === 1) return shown[0];
  for (const session of shown) session.close();
  return null;
});

export async function waitFor(what, fn, timeout = 10000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      last = await fn();
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${what} (last: ${last})`);
}

export class Session {
  constructor(url) {
    this.ws = new WebSocket(url);
    this.id = 0;
    this.pending = new Map();
    this.listeners = new Map();
    this.ws.onmessage = (e) => {
      const msg = JSON.parse(e.data);
      if (msg.method) for (const f of [...(this.listeners.get(msg.method) ?? [])]) f(msg.params);
      const p = this.pending.get(msg.id);
      if (p) {
        this.pending.delete(msg.id);
        msg.error ? p.reject(new Error(msg.error.message)) : p.resolve(msg.result);
      }
    };
    this.open = new Promise((r, j) => { this.ws.onopen = r; this.ws.onerror = j; });
    // A closed connection (the browser exited) answers nothing: fail what waits at once.
    this.ws.onclose = () => {
      for (const p of this.pending.values()) p.reject(new Error("the DevTools connection closed"));
      this.pending.clear();
    };
  }
  async send(method, params = {}) {
    await this.open;
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`DevTools ${method} got no answer within ${CALL_TIMEOUT_MS} ms`));
      }, CALL_TIMEOUT_MS);
      const done = (f) => (v) => { clearTimeout(timer); f(v); };
      this.pending.set(id, { resolve: done(resolve), reject: done(reject) });
    });
  }
  async eval(expression, userGesture = false) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
    return r.result.value;
  }
  /**
   * Calls `fn` in the page with `args` and returns its result (awaited, by value). `fn` is
   * a self-contained function or its source; the arguments are passed as values, never
   * spliced into source text, so a selector or label cannot change the code that runs.
   */
  async call(fn, ...args) {
    // A fresh handle on the page's global object each time: a navigation invalidates it.
    this.calls = (this.calls ?? 0) + 1;
    const objectGroup = `e2e-call-${this.calls}`;
    const { result: global } = await this.send("Runtime.evaluate", { expression: "globalThis", objectGroup });
    try {
      const r = await this.send("Runtime.callFunctionOn", {
        functionDeclaration: String(fn), objectId: global.objectId, arguments: args.map((value) => ({ value })),
        awaitPromise: true, returnByValue: true,
      });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.text);
      return r.result.value;
    } finally {
      // Gone with its page if it navigated; nothing else holds the handle.
      this.send("Runtime.releaseObjectGroup", { objectGroup }).catch(() => {});
    }
  }
  /** The next event `method`, or an error after `timeout` ms. */
  once(method, timeout = CALL_TIMEOUT_MS) {
    const event = new Promise((resolve, reject) => {
      const list = this.listeners.get(method) ?? new Set();
      const timer = setTimeout(() => {
        list.delete(f);
        reject(new Error(`no ${method} event within ${timeout} ms`));
      }, timeout);
      const f = (params) => { clearTimeout(timer); list.delete(f); resolve(params); };
      list.add(f);
      this.listeners.set(method, list);
    });
    // Waited for later, or not at all if the check fails first: a timeout then must not
    // end the run as an unhandled rejection.
    event.catch(() => {});
    return event;
  }
  close() { this.ws.close(); }
}

/**
 * A check named `name`, run by `runSuite` at its place in the plan. A check that does not
 * finish within `timeout` ms fails with a message and the run goes on.
 */
export function check(name, fn, timeout = CHECK_TIMEOUT_MS) {
  return { name, fn, timeout };
}
/**
 * Thrown by a check whose subject the environment lacks (a libcef without a patch the
 * feature needs, a program that is not installed), after checking what it can: the run
 * prints it as "SKIP" with the reason, never as a pass.
 */
export class Skipped extends Error {}

/**
 * BROWSER_E2E_REQUIRE_PATCHED=1, for release runs: the libcef must carry every patch in
 * `patches/cef/` (docs/libcef-builds.md). A check that would be skipped for a stock
 * libcef fails instead, and the run fails if the browser says on standard error that
 * its libcef lacks a patch (`STOCK_LIBCEF`).
 */
export const requirePatched = process.env.BROWSER_E2E_REQUIRE_PATCHED === "1";

/**
 * What the browser says on standard error, once per start, for each libcef patch it
 * does not find: the keyboard lock patch (ADR 0052), the pop-up patch (ADR 0040),
 * discarding in place with audibility (ADR 0037), WebAuthn (ADR 0073) and optional
 * components with the Widevine check (ADR 0078).
 */
export const STOCK_LIBCEF = {
  keyboardLock: "this libcef lets pages lock the keyboard",
  blockedPopups: "this libcef cannot report blocked pop-ups",
  discardInPlace: "this libcef lacks the browser's patch",
  webauthn: "this libcef cannot hand WebAuthn requests",
  components: "this libcef cannot limit Chromium's components",
};

/**
 * What a check whose subject needs a libcef patch throws on a stock libcef: a `Skipped`
 * with `reason`, or under BROWSER_E2E_REQUIRE_PATCHED=1 an error that fails the check.
 */
export const needsPatch = (reason) =>
  requirePatched ? new Error(`${reason} (BROWSER_E2E_REQUIRE_PATCHED=1 makes this a failure)`) : new Skipped(reason);

/**
 * Something done at its place in the run that is not a check: it is run whatever
 * BROWSER_E2E_ONLY selects, and a failure ends the run as a harness failure.
 */
export function step(fn) {
  return { step: true, fn };
}

/** The UI page's DevTools session, and the surface's (the page menus and cards are drawn on). */
export let ui;
export let surf;
export const uiState = async () => JSON.parse(await ui.eval("JSON.stringify(state)"));
export const command = (cmd) =>
  ui.call((request) => new Promise((r) => cefQuery({ request, onSuccess: r, onFailure: (c, m) => r("ERR " + c + " " + m) })),
    JSON.stringify(cmd));
/**
 * Waits until the page's finite animations (rows gliding, items sliding in) are over, so
 * a position read next is where the element stays; endless ones (spinners) are ignored.
 * The first-run flow's handwritten step names write for up to 3.4 s ("passwords").
 */
export const atRest = (session) => waitFor("the page at rest", () => session.eval(`document.getAnimations()
  .every((a) => a.playState !== "running" || a.effect?.getTiming().iterations === Infinity)`), 5000);
export const activeTitle = async () => {
  const s = await uiState();
  return s.tabs.find((t) => t.id === s.active)?.title;
};

/**
 * Runs `plan` (checks and steps, in order) against one browser and prints the results:
 * "PASS  name", or "FAIL  name" or "SKIP  name" with the reason, then "N/M passed" and
 * how many were skipped. Exits non-zero if a check failed.
 *
 * BROWSER_E2E_ONLY=<regular expression> runs only the checks whose name matches it (for
 * working on a group of checks; the full run is what counts). BROWSER_E2E_LIST=1 prints
 * the names of the checks that would run, in order, and starts nothing.
 */
export async function runSuite(plan) {
  const selected = (item) => item.step || !process.env.BROWSER_E2E_ONLY || new RegExp(process.env.BROWSER_E2E_ONLY).test(item.name);
  if (process.env.BROWSER_E2E_LIST) {
    for (const item of plan) if (!item.step && selected(item)) console.log(item.name);
    process.exit(0);
  }
  await launch();
  const results = [];
  try {
    await connect();

    for (const item of plan) {
      if (!selected(item)) continue;
      if (item.step) {
        await item.fn();
        continue;
      }
      // A check that does not finish within its timeout fails with a message and the run
      // goes on; what it left running may disturb later checks, which the message says.
      let timer;
      const limit = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`did not finish within ${item.timeout} ms (later checks may be affected)`)), item.timeout);
      });
      try {
        await Promise.race([item.fn(), limit]);
        results.push([item.name, "PASS"]);
      } catch (e) {
        results.push([item.name, e instanceof Skipped ? `SKIP: ${e.message}` : `FAIL: ${e.message}`]);
      } finally {
        clearTimeout(timer);
      }
    }
  } catch (e) {
    results.push(["harness", `FAIL: ${e.message}`]);
  } finally {
    ui?.close();
    if (child.exitCode === null) child.kill("SIGTERM");
    // Windows keeps the profile's files locked until the browser has exited.
    await Promise.race([exited, sleep(15000)]);
    stopFixtures();
    // A browser killed just now may still be writing into it. A profile that cannot be
    // removed is reported with the results, which are printed whatever happens here.
    try {
      rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
    } catch (e) {
      results.push(["harness", `FAIL: cannot remove the throwaway profile ${profile}: ${e.message}`]);
    }
    if (importHome) rmSync(importHome, { recursive: true, force: true });
    display?.server.kill("SIGTERM");
    stopPortalBus();
    if (windows) {
      for (const f of readdirSync(downloads).filter((f) => !downloadsBefore.has(f))) rmSync(join(downloads, f), { force: true });
    } else {
      rmSync(downloads, { recursive: true, force: true });
    }
  }

  if (requirePatched) {
    const missing = Object.values(STOCK_LIBCEF).filter((line) => stderr.includes(line));
    results.push(["the libcef carries every patch (BROWSER_E2E_REQUIRE_PATCHED=1)",
      missing.length ? `FAIL: the browser said: ${missing.join("; ")}` : "PASS"]);
  }
  let failed = 0;
  let skipped = 0;
  for (const [name, status] of results) {
    if (status.startsWith("SKIP")) skipped++;
    else if (status !== "PASS") failed++;
    console.log(`${status.padEnd(6).slice(0, 4)}  ${name}${status === "PASS" ? "" : `\n      ${status}`}`);
  }
  const errors = stderr.split("\n").filter((l) => /^error:|^warning:|:ERROR:/.test(l) && !/portal\.Secret/.test(l));
  if (errors.length) console.log(`\nstderr errors:\n  ${errors.join("\n  ")}`);
  const passed = results.length - failed - skipped;
  console.log(`\n${passed}/${results.length} passed${skipped ? `, ${skipped} skipped` : ""}`);
  process.exit(failed ? 1 : 0);
}
