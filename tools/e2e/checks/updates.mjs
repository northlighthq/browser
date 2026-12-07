// The update check (crates/app/src/updates): a signed release manifest fetched on a
// timer, against the fixture server of lib/fixtures.mjs and throwaway Ed25519 keys made
// here (a root key, which the switch names, delegating to a release key). Only the
// launch of the first step below passes --test-update-check (throwaway profiles only),
// with a 2 s period, 40 s before the user is told that no manifest could be had, and the
// install kind of a system package, so no other check ever sees these requests.
//
// Order: last. The first step quits the browser and starts it again with the switch; the
// checks then run in the order listed, each serving the next manifest (serials rise as a
// maintainer's would), and none leaves 40 s between accepted manifests until the last,
// which withholds the manifest on purpose and serves an up-to-date one again at its end.

import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { origin, updateFixture } from "../lib/fixtures.mjs";
import { check, child, command, exited, relaunch, sleep, step, stderr, ui, uiState, waitFor } from "../lib/harness.mjs";

const PERIOD_MS = 2000;
/** How long without an accepted manifest before the browser says so. */
const STALE_MS = 40_000;
/** The domain strings of release manifest and delegation signatures (`package::releases`). */
const DOMAIN = Buffer.from("browser release manifest v1\0");
const DELEGATION_DOMAIN = Buffer.from("browser release delegation v1\0");
/** This machine's architecture as the manifest names it. */
const ARCH = { x64: "x86_64", arm64: "aarch64" }[process.arch];
const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
/** This copy's version: the `app` crate's. */
const running = /^version = "([^"]+)"/m.exec(readFileSync(resolve(repo, "crates/app/Cargo.toml"), "utf8"))[1];
// The next patch version: newer than the running one, also when that is a pre-release.
const [major, minor, patch] = running.split("-")[0].split(".").map(Number);
const newer = `${major}.${minor}.${patch + 1}`;

const keyOf = () => {
  const pair = generateKeyPairSync("ed25519");
  return { ...pair, hex: Buffer.from(pair.publicKey.export({ format: "jwk" }).x, "base64url").toString("hex") };
};
const rootKey = keyOf();
const releaseKey = keyOf();
const strangerKey = keyOf();
const time = (ms) => new Date(ms).toISOString().replace(/\.\d{3}Z$/, "Z");
const DAY = 86_400_000;

/** The root key's delegation to the release key: its fields at fixed widths, signed. */
const delegation = (() => {
  const expires = Math.floor((Date.now() + 100 * DAY) / 1000);
  const fields = Buffer.alloc(48);
  Buffer.from(releaseKey.hex, "hex").copy(fields, 0);
  fields.writeBigUInt64BE(1n, 32);
  fields.writeBigInt64BE(BigInt(expires), 40);
  return {
    key: releaseKey.hex,
    serial: 1,
    expires: time(expires * 1000),
    signature: sign(null, Buffer.concat([DELEGATION_DOMAIN, fields]), rootKey.privateKey).toString("hex"),
  };
})();

/** A manifest of `channel` listing `version` (minimum `minimum`), signed by `signer`;
 * `expired` dates it in the past. The suite's build follows the stable channel. */
function manifest(name, { serial, version, minimum = "0.0.0", signer = releaseKey, expired = false, channel = "stable" }) {
  const now = Date.now();
  const generated = expired ? now - 10 * DAY : now - DAY;
  const text = JSON.stringify({
    format: 1,
    serial,
    generated: time(generated),
    expires: time(expired ? now - DAY : now + 7 * DAY),
    channel,
    arch: ARCH,
    delegation,
    releases: [{
      version,
      date: time(now).slice(0, 10),
      notes: `https://example.org/releases/${version}`,
      minimum,
      artifacts: [{
        kind: "deb",
        file: `browser_${version}_amd64.deb`,
        size: 1234,
        sha256: createHash("sha256").update(version).digest("hex"),
      }],
    }],
  }, null, 2);
  const bytes = Buffer.from(text);
  return { name, manifest: bytes, signature: sign(null, Buffer.concat([DOMAIN, bytes]), signer.privateKey) };
}

/** Serves `served` and waits until the browser fetched its manifest and signature. */
async function serveAndWait(served) {
  updateFixture.served = served;
  const from = updateFixture.log.length;
  await waitFor(`the browser fetching ${served.name}`, () =>
    updateFixture.log.slice(from).some((r) => r.name === served.name && r.path.endsWith(".sig")), 4 * PERIOD_MS + 5000);
}

// Not a check: starts the browser again with the update check pointed at the fixture
// server, which serves an up-to-date manifest from the start.
let stderrBefore = 0;
export const restartWithUpdateCheck = step(async () => {
  updateFixture.served = manifest("current", { serial: 2, version: running });
  if (child.exitCode === null && child.signalCode === null) {
    await command({ cmd: "quit" }).catch((e) => {
      if (!e.message.includes("connection closed")) throw e;
    });
    const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
    if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
  }
  stderrBefore = stderr.length;
  if (!ARCH) throw new Error(`no release manifest for ${process.arch}`);
  await relaunch(`${origin}/one.html`, [
    `--test-update-check=${updateFixture.url}|${rootKey.hex}|${PERIOD_MS}|${STALE_MS}|system`,
  ]);
  // Tabs the restore checks left are offered again; they are not needed here.
  if ((await uiState()).sessionRestore.offer) await command({ cmd: "restore_session", answer: "discard" });
});

export const upToDateShowsNothing = check("update check: an up-to-date manifest is fetched with two bare requests and shows nothing", async () => {
  const s = await waitFor("the first check", async () => {
    const s = await uiState();
    return s.settings.updates.newest === running ? s : null;
  }, 4 * PERIOD_MS + 10000);
  const u = s.settings.updates;
  if (!u.available || !u.enabled || u.kind !== "system" || u.error) throw new Error(`settings: ${JSON.stringify(u)}`);
  if (s.update) throw new Error(`a notice for the running version: ${JSON.stringify(s.update)}`);
  const requests = updateFixture.log.filter((r) => r.name === "current");
  for (const r of requests) {
    const extra = Object.keys(r.headers).filter((h) => h !== "host" && h !== "connection");
    if (extra.length) throw new Error(`${r.path} carried ${extra.map((h) => `${h}: ${r.headers[h]}`).join(", ")}`);
  }
  if (!stderr.slice(stderrBefore).includes("--test-update-check")) throw new Error("stderr does not warn about the test switch");
});

export const refusedManifestsShowNothing = check("update check: lower serial, bad signature, expired and other channels' manifests are refused with a warning and no notice", async () => {
  for (const [served, why] of [
    [manifest("rolled back", { serial: 1, version: newer }), "older than serial 2"],
    [manifest("beta", { serial: 3, version: newer, channel: "beta" }), "for the beta channel, and this copy follows stable"],
    [manifest("stranger", { serial: 3, version: newer, signer: strangerKey }), "signature does not verify"],
    [manifest("expired", { serial: 3, version: newer, expired: true }), "expired on"],
  ]) {
    const before = stderr.length;
    await serveAndWait(served);
    await waitFor(`the warning about ${served.name}`, () =>
      stderr.slice(before).split("\n").some((l) => l.startsWith("warning: update check:") && l.includes(why)), 5000);
    // The warning is printed before the new error reaches the UI page.
    const s = await waitFor(`settings to say ${why}`, async () => {
      const s = await uiState();
      if (!s.settings.updates.error?.includes(why)) throw new Error(`settings say ${s.settings.updates.error}`);
      return s;
    }, 5000);
    if (s.update) throw new Error(`a notice after the ${served.name} manifest: ${JSON.stringify(s.update)}`);
    if (s.settings.updates.newest !== running) throw new Error(`the newest release is now ${s.settings.updates.newest}`);
  }
});

export const newerReleaseShowsNotice = check("update check: a newer release shows a quiet notice once, saying how to update a system install", async () => {
  await serveAndWait(manifest("newer", { serial: 3, version: newer }));
  const s = await waitFor("the notice", async () => {
    const s = await uiState();
    return s.update ? s : null;
  }, 5000);
  const n = s.update;
  if (n.version !== newer || n.running !== running || n.required) throw new Error(`notice: ${JSON.stringify(n)}`);
  if (n.notes !== `https://example.org/releases/${newer}` || !n.how.includes("system's updater")) throw new Error(`notice: ${JSON.stringify(n)}`);
  if (s.settings.updates.error) throw new Error(`settings still show ${s.settings.updates.error}`);
  await waitFor("the notice drawn", () => ui.eval("!!document.querySelector('.notice.update:not(.danger)')"));
  await command({ cmd: "dismiss_update_notice" });
  await waitFor("the notice gone", async () => !(await uiState()).update);
  // The next check finds the same release: not shown again.
  const from = updateFixture.log.length;
  await waitFor("another check", () => updateFixture.log.slice(from).some((r) => r.path.endsWith(".sig")), 4 * PERIOD_MS + 5000);
  await sleep(500);
  if ((await uiState()).update) throw new Error("the same release was shown again");
});

export const requiredUpdateShowsEveryTime = check("update check: below a release's minimum the notice says it is a security update, after every check", async () => {
  await serveAndWait(manifest("required", { serial: 4, version: newer, minimum: newer }));
  const first = await waitFor("the security notice", async () => {
    const { update } = await uiState();
    return update?.required ? update : null;
  }, 5000);
  if (first.version !== newer) throw new Error(`notice: ${JSON.stringify(first)}`);
  await waitFor("the notice drawn", () => ui.eval("!!document.querySelector('.notice.update.danger')"));
  await command({ cmd: "dismiss_update_notice" });
  await waitFor("the notice gone", async () => !(await uiState()).update);
  await waitFor("the security notice again", async () => (await uiState()).update?.required, 4 * PERIOD_MS + 5000);
});

export const turnedOffMakesNoRequest = check("update check: turned off, no request is made and the notice goes; turned on, checks resume", async () => {
  await command({ cmd: "set_update_check", enabled: false });
  const s = await uiState();
  if (s.settings.updates.enabled || s.update) throw new Error(`after turning it off: ${JSON.stringify(s.settings.updates)}, notice ${JSON.stringify(s.update)}`);
  // A request already on its way may still arrive.
  await sleep(1000);
  const from = updateFixture.log.length;
  await sleep(3 * PERIOD_MS);
  const made = updateFixture.log.slice(from);
  if (made.length) throw new Error(`requests while off: ${made.map((r) => r.path).join(", ")}`);
  // Back on, with an up-to-date manifest, as the suite found it.
  updateFixture.served = manifest("current again", { serial: 5, version: running });
  await command({ cmd: "set_update_check", enabled: true });
  await serveAndWait(updateFixture.served);
  await waitFor("the newest release back to this copy", async () => (await uiState()).settings.updates.newest === running, 5000);
  if ((await uiState()).update) throw new Error("a notice for an up-to-date manifest");
});

export const withheldManifestIsReported = check("update check: with no manifest accepted for the stale time, a notice says so once; a current one ends it", async () => {
  // The host answers 404 from now on, as one withholding the manifest would.
  updateFixture.served = null;
  const s = await waitFor("the notice saying no manifest could be had", async () => {
    const s = await uiState();
    return s.updateStale ? s : null;
  }, STALE_MS + 4 * PERIOD_MS + 5000);
  if (!s.updateStale.why.includes("404")) throw new Error(`stale notice: ${JSON.stringify(s.updateStale)}`);
  if (s.update) throw new Error(`a release notice too: ${JSON.stringify(s.update)}`);
  if (!stderr.split("\n").some((l) => l.startsWith("warning: update check: no current release manifest since"))) {
    throw new Error("stderr does not say since when no manifest was accepted");
  }
  await waitFor("the notice drawn", () => ui.eval("!!document.querySelector('.notice.update-stale')"));
  await command({ cmd: "dismiss_update_notice" });
  await waitFor("the notice gone", async () => !(await uiState()).updateStale);
  // Told once: the next failed checks show nothing.
  const from = updateFixture.log.length;
  await waitFor("two more checks", () => updateFixture.log.slice(from).length >= 2, 4 * PERIOD_MS + 5000);
  if ((await uiState()).updateStale) throw new Error("the stale notice was shown again");
  // Up to date again, as the suite found it.
  await serveAndWait(manifest("current at last", { serial: 6, version: running }));
  await waitFor("the error gone", async () => (await uiState()).settings.updates.error === null, 5000);
}, STALE_MS + 60_000);
