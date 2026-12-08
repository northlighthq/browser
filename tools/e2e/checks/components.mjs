// Chromium's components and the Widevine CDM (security::components, security::widevine,
// ADR 0078): a Widevine hint planted in the profile loads nothing while Widevine is
// off, and the components chosen in the settings reach libcef as switches, only on a
// libcef that can limit the updater to them.
//
// Order: while the browser is stopped (after onboarding.backToProfile). Each check
// starts the browser on a new profile of its own, with the update server pointed at a
// closed local port so that nothing reaches Google, and stops it again; `backToProfile`
// removes the last one and points the next start at the suite's profile.

import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { STOCK_LIBCEF, Session, binary, check, child, command, devtoolsPort, exited, noticeMatching, profile, relaunch, sleep, step, stderr, uiState, useProfile, waitFor } from "../lib/harness.mjs";

/** The suite's profile while these checks use their own. */
let suiteProfile = null;

const WIDEVINE_ID = "oimompecagnajdejgnnjijobebaeigek";
const HYPHENATION_ID = "jamhcnnkihinmdlkakkaopbjbbcngflc";
// The update server: a closed port of this machine, so an allowed component is asked
// for there and nowhere else (`--component-updater`, throwaway profiles only).
const NO_UPDATES = "--component-updater=url-source=http://127.0.0.1:9/service/update2/json";

const running = () => child.exitCode === null && child.signalCode === null;

/** Quits the browser and waits for it to exit. */
const stop = async () => {
  if (!running()) return;
  await command({ cmd: "quit" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`the browser exited with code ${code}, signal ${signal}`);
};

/**
 * Stops the browser and points the next start at a new profile holding `settings`, with
 * the suite's filter lists so nothing is downloaded; returns the profile.
 */
const newProfile = async (settings) => {
  await stop();
  const fresh = mkdtempSync(join(tmpdir(), "browser-e2e-components-"));
  cpSync(join(suiteProfile ?? profile, "filter-lists"), join(fresh, "filter-lists"), { recursive: true });
  writeFileSync(join(fresh, "settings.json"), JSON.stringify({ onboarded: true, ...settings }));
  const before = useProfile(fresh);
  if (suiteProfile) rmSync(before, { recursive: true, force: true });
  else suiteProfile = before;
  return fresh;
};

/**
 * The command lines of the browser's processes on the profile in use, by pid, padded
 * with spaces: Chromium retitles its child processes, joining their switches with
 * spaces in place of the separators.
 */
const processes = () => {
  const found = new Map();
  for (const pid of readdirSync("/proc").filter((p) => /^\d+$/.test(p))) {
    let args;
    try {
      args = ` ${readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " ")} `;
    } catch {
      continue;
    }
    if (Number(pid) === child.pid || args.includes(` --user-data-dir=${profile} `)) found.set(Number(pid), args);
  }
  return found;
};

/** The generic zygote: the one the CDM service is forked from. */
const genericZygote = (procs) =>
  [...procs].find(([, args]) => args.includes(" --type=zygote ") && !args.includes(" --no-zygote-sandbox "));

export const plantedHintIgnored = check("a Widevine hint planted in the profile loads nothing while Widevine is off", async () => {
  const fresh = await newProfile({});
  // A library that is not Google's where a Widevine CDM would be, with a valid
  // manifest, and the hint Chromium's component updater writes, naming it.
  const cdmRoot = join(fresh, "WidevineCdm");
  const dir = join(cdmRoot, "4.10.9999.0");
  const planted = join(dir, "_platform_specific", process.arch === "arm64" ? "linux_arm64" : "linux_x64", "libwidevinecdm.so");
  mkdirSync(dirname(planted), { recursive: true });
  copyFileSync(join(dirname(binary), "libvulkan.so.1"), planted);
  writeFileSync(join(dir, "manifest.json"), JSON.stringify({
    manifest_version: 2,
    name: "WidevineCdm",
    version: "4.10.9999.0",
    "x-cdm-module-versions": "4",
    "x-cdm-interface-versions": "10",
    "x-cdm-host-versions": "10,11",
    "x-cdm-codecs": "vp8,vp09,avc1,av01",
    "x-cdm-persistent-license-support": false,
    "x-cdm-supported-encryption-schemes": ["cenc", "cbcs"],
  }));
  const hint = join(cdmRoot, "latest-component-updated-widevine-cdm");
  writeFileSync(hint, JSON.stringify({ Path: dir }));
  const from = stderr.length;
  await relaunch(`${origin}/one.html`, [NO_UPDATES]);
  const stock = stderr.slice(from).includes(STOCK_LIBCEF.components);
  // Every process the zygotes start exists once the first tab drew; the zygotes, which
  // would have loaded the library before their sandbox, exist before.
  await waitFor("a zygote", () => genericZygote(processes()));
  const unread = [];
  for (const [pid, args] of processes()) {
    let maps;
    try {
      maps = readFileSync(`/proc/${pid}/maps`, "utf8");
    } catch (e) {
      unread.push(`${pid} (${args.match(/ --type=(\S+)/)?.[1] ?? "browser"}): ${e.code}`);
      continue;
    }
    if (maps.includes(planted) || maps.includes("libwidevinecdm") || maps.includes("memfd:widevine-cdm")) {
      throw new Error(`process ${pid} (${args.trim()}) mapped the planted library`);
    }
  }
  const [zygote] = genericZygote(processes());
  if (unread.some((u) => u.startsWith(`${zygote} `))) throw new Error(`the generic zygote's memory map could not be read: ${unread.join(", ")}`);
  if (stock) {
    // The browser's own check moved the hint aside before the engine started, and said
    // so in the window: the library is not Google's.
    if (existsSync(hint) || !existsSync(join(cdmRoot, "latest-component-updated-widevine-cdm.refused"))) {
      throw new Error("the hint was not set aside");
    }
    if (!stderr.slice(from).includes("set aside the Widevine hint")) throw new Error("no warning on standard error");
    await waitFor("the notice", () => noticeMatching("A Widevine CDM was kept out of the browser's processes"));
  } else {
    // The patched libcef ignores the hint itself: nothing to move, nothing to say.
    if (!existsSync(hint)) throw new Error("the browser moved a hint the patched libcef ignores");
    if (await noticeMatching("Widevine")) throw new Error("a notice about a hint the patched libcef ignores");
  }
});

export const chosenComponentsReachLibcef = check("the chosen components reach libcef as switches, and only a patched libcef gets them", async () => {
  await newProfile({ privacy: { components: { hyphenation: true, widevine: true } } });
  const from = stderr.length;
  // `Browser.getBrowserCommandLine` answers only with --enable-automation.
  await relaunch(`${origin}/one.html`, [NO_UPDATES, "--enable-automation"]);
  const stock = stderr.slice(from).includes(STOCK_LIBCEF.components);
  const version = await (await fetch(`http://127.0.0.1:${devtoolsPort}/json/version`)).json();
  const browser = new Session(version.webSocketDebuggerUrl);
  let args;
  try {
    ({ arguments: args } = await browser.send("Browser.getBrowserCommandLine"));
  } finally {
    browser.close();
  }
  const has = (s) => args.includes(s);
  const allowed = `--allowed-components=${HYPHENATION_ID},${WIDEVINE_ID}`;
  const components = (await uiState()).settings.components;
  if (components.startedWith.hyphenation !== true || components.startedWith.widevine !== true) {
    throw new Error(`settings: ${JSON.stringify(components)}`);
  }
  if (stock) {
    if (!has("--disable-component-update") || args.some((a) => a.startsWith("--allowed-components")) || has("--allow-widevine-cdm")) {
      throw new Error(`a stock libcef got ${args.join(" ")}`);
    }
    if (components.patched || !components.refused) throw new Error(`settings: ${JSON.stringify(components)}`);
    if (!stderr.slice(from).includes(components.refused)) throw new Error("the refusal is not on standard error");
    return;
  }
  if (!has(allowed) || !has("--allow-widevine-cdm") || has("--disable-component-update")) {
    throw new Error(`the patched libcef got ${args.join(" ")}`);
  }
  // The CDM's choice reaches the zygote, which reads it before its sandbox.
  const [, zygote] = await waitFor("the generic zygote", () => genericZygote(processes()));
  if (!zygote.includes(" --allow-widevine-cdm ")) throw new Error(`the zygote got ${zygote.trim()}`);
  if (!components.patched || components.refused) throw new Error(`settings: ${JSON.stringify(components)}`);
});

// Not a check: stops the browser, removes the last profile and points the next start at
// the suite's.
export const backToProfile = step(async () => {
  await stop();
  if (!suiteProfile) return;
  rmSync(useProfile(suiteProfile), { recursive: true, force: true });
  suiteProfile = null;
});
