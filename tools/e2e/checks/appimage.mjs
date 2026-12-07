// A copy started from an AppImage (ADR 0058), simulated with --test-appimage, and the
// installation the root-owned updater made, read from a directory of the test's own
// (--test-installation); both switches are for throwaway profiles only, and with them
// the browser never runs pkexec or the updater. `noSandboxRefused` runs the executable
// on a profile of its own where it pretends user namespaces are unavailable
// (--simulate-no-userns): it must stop before CEF with the reason. The install card is
// offered on a start, "Install" fails visibly without an AppImage, "Run without
// installing" closes it and, remembered, keeps it closed at the next start. Settings,
// Privacy ("Connections the browser makes") shows the installation's version, newest
// release and update mode, and a mode change the updater refuses leaves the mode shown
// as it was and leaves a message in the notice tray.
//
// Order: last (after the update checks, whose switch the restarts here drop). The
// first step stops the browser; each check starts it again with the switches it needs,
// on the suite's profile, and leaves it running with the settings closed. Linux only.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { origin } from "../lib/fixtures.mjs";
import { binary, check, child, command, exited, profile, relaunch, sleep, step, ui, uiState, waitFor } from "../lib/harness.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

const NAME = "northlight-browser";
/** The marker "Run without installing" leaves in the profile (`updates::install::PORTABLE_MARKER`). */
const MARKER = "run-without-installing";
const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const running = /^version = "([^"]+)"/m.exec(readFileSync(resolve(repo, "crates/app/Cargo.toml"), "utf8"))[1];
// The next patch version: newer than the running one, also when that is a pre-release.
const [major, minor, patch] = running.split("-")[0].split(".").map(Number);
const newer = `${major}.${minor}.${patch + 1}`;
/** The installation's root (`--test-installation`), empty until `settingsShowInstallation`. */
let installation = null;

/** Stops the browser cleanly. */
async function stop() {
  if (child.exitCode !== null || child.signalCode !== null) return;
  await command({ cmd: "quit" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
}

/** Starts the browser again as a copy from an AppImage, reading the installation from `installation`. */
async function startAsAppImage() {
  await stop();
  await relaunch(`${origin}/one.html`, ["--test-appimage", `--test-installation=${installation}`]);
  if ((await uiState()).sessionRestore.offer) await command({ cmd: "restore_session", answer: "discard" });
}

// Not a check: an empty installation root, so that no installation exists.
export const prepare = step(async () => {
  installation = mkdtempSync(join(tmpdir(), "browser-e2e-installation-"));
  rmSync(join(profile, MARKER), { force: true });
});

export const noSandboxRefused = check("appimage: without user namespaces a copy stops before CEF and says why", async () => {
  const run = (extra) => {
    const dir = mkdtempSync(join(tmpdir(), "browser-e2e-nosandbox-"));
    try {
      const r = spawnSync(binary, [`--user-data-dir=${dir}`, "--test-appimage", "--simulate-no-userns", ...extra], {
        env: { ...process.env, LD_LIBRARY_PATH: dirname(binary) },
        encoding: "utf8",
        timeout: 20000,
      });
      // CEF writes "Local State" into the profile as soon as it starts.
      return { status: r.status, stderr: r.stderr, cef: existsSync(join(dir, "Local State")) };
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };
  const plain = run([]);
  if (plain.status !== 1 || !plain.stderr.includes("cannot run without installing") || !plain.stderr.includes("starts nothing")) {
    throw new Error(`status ${plain.status}: ${plain.stderr}`);
  }
  const portable = run(["--portable"]);
  if (portable.status !== 1 || !portable.stderr.includes("never runs without its sandbox")) {
    throw new Error(`--portable: status ${portable.status}: ${portable.stderr}`);
  }
  if (plain.cef || portable.cef) throw new Error("CEF started");
});

export const installCardOffered = check("appimage: the install card offers the update modes; Install fails visibly without an AppImage", async () => {
  await startAsAppImage();
  const offer = await waitFor("the install card", async () => (await uiState()).installOffer, 10000);
  if (offer.step !== "offered" || offer.error) throw new Error(`offer: ${JSON.stringify(offer)}`);
  // An offer made at start: it waits in the notice tray, not next to the page.
  const slot = (await uiState()).noticeOrder.find((s) => s.kind === "install_offer");
  if (slot?.placement !== "tray") throw new Error(`slot: ${JSON.stringify(slot)}`);
  const sheet = await waitFor("the sheet", () => ui.eval(`(() => {
    const s = document.querySelector(".notice-tray .install-sheet");
    if (!s) return null;
    return {
      title: s.getAttribute("aria-label"),
      modes: [...s.querySelectorAll(".update-mode input")].map((i) => i.value + (i.checked ? "*" : "")),
      buttons: [...s.querySelectorAll(".notice-actions button")].map((b) => b.innerText.trim()),
    };
  })()`));
  if (sheet.title !== "Install Northlight Browser") throw new Error(`title ${sheet.title}`);
  if (sheet.modes.join() !== "silent*,ask,notify") throw new Error(`modes ${sheet.modes}`);
  if (sheet.buttons.join() !== "Run without installing,Install") throw new Error(`buttons ${sheet.buttons}`);
  await ui.eval(`[...document.querySelectorAll(".install-sheet .update-mode input")].find((i) => i.value === "ask").click()`);
  await ui.eval(`[...document.querySelectorAll(".install-sheet button")].find((b) => b.innerText.trim() === "Install").click()`);
  const failed = await waitFor("the install to fail", async () => {
    const o = (await uiState()).installOffer;
    return o?.step === "failed" ? o : null;
  }, 10000);
  if (!failed.error.includes("no AppImage to install")) throw new Error(`error: ${failed.error}`);
  await waitFor("the failure on the sheet", () => ui.eval(
    `document.querySelector(".install-sheet")?.innerText.includes("no AppImage to install")`));
  await ui.eval(`[...document.querySelectorAll(".install-sheet button")].find((b) => b.innerText.trim() === "Run without installing").click()`);
  await waitFor("the card closed", async () => !(await uiState()).installOffer && !(await ui.eval("!!document.querySelector('.install-sheet')")));
  await sleep(500);
  if (existsSync(join(profile, MARKER))) throw new Error("the choice was kept although not asked to");
});

export const portableRemembered = check("appimage: Run without installing, remembered, keeps the card closed at the next start", async () => {
  await startAsAppImage();
  await waitFor("the install card again", async () => (await uiState()).installOffer?.step === "offered", 10000);
  await waitFor("the sheet", () => ui.eval("!!document.querySelector('.install-sheet .notice-remember input')"));
  await ui.eval(`document.querySelector(".install-sheet .notice-remember input").click()`);
  await ui.eval(`[...document.querySelectorAll(".install-sheet button")].find((b) => b.innerText.trim() === "Run without installing").click()`);
  await waitFor("the card closed", async () => !(await uiState()).installOffer);
  await waitFor("the choice kept", () => existsSync(join(profile, MARKER)), 5000);
  await startAsAppImage();
  await sleep(2000);
  if ((await uiState()).installOffer) throw new Error("the card was offered again");
  const s = (await uiState()).settings.installation;
  if (!s.canInstall || s.managed) throw new Error(`settings: ${JSON.stringify(s)}`);
});

export const settingsShowInstallation = check("appimage: Settings show the installation's mode; a refused change leaves it as it was", async () => {
  const now = Math.floor(Date.now() / 1000);
  mkdirSync(join(installation, "var/lib", NAME), { recursive: true });
  mkdirSync(join(installation, "etc", NAME), { recursive: true });
  writeFileSync(join(installation, "var/lib", NAME, "state.json"), JSON.stringify({
    version: running, installed: now - 86400, seen: null, delegation: 1, checked: now - 3600, error: null, newest: newer,
  }, null, 2));
  writeFileSync(join(installation, "etc", NAME, "update.conf"), "mode = ask\n");
  await startAsAppImage();
  const i = await waitFor("the installation read", async () => {
    const i = (await uiState()).settings.installation;
    return i.managed ? i : null;
  }, 10000);
  if (i.mode !== "ask" || i.installedVersion !== running || i.newest !== newer || !i.updateAvailable || i.canInstall || i.error) {
    throw new Error(`installation: ${JSON.stringify(i)}`);
  }
  if ((await uiState()).installOffer) throw new Error("the install card is offered beside an installation");
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await openSettingsPage("privacy");
  const modes = () => ui.eval(`[...document.querySelectorAll(".settings .update-mode input")].map((i) => i.value + (i.checked ? "*" : "")).join()`);
  await waitFor("the update modes", async () => (await modes()) === "silent,ask*,notify");
  const text = await ui.eval(`document.querySelector(".settings .installation-mode")?.innerText ?? ""`);
  if (!text.includes(`Installed ${running}`) || !text.includes(`newest release ${newer}`)) throw new Error(`text: ${text}`);
  if (await ui.eval(`[...document.querySelectorAll(".installation-actions button")].find((b) => b.innerText.includes("Update now"))?.disabled !== false`)) {
    throw new Error("Update now is not offered for a newer release");
  }
  // The browser refuses to run the updater for a test installation, as it would report
  // a dismissed password prompt: the mode stays, and the reason is shown.
  await ui.eval(`[...document.querySelectorAll(".settings .update-mode input")].find((i) => i.value === "notify").click()`);
  const after = await waitFor("the refusal", async () => {
    const i = (await uiState()).settings.installation;
    return i.failed ? i : null;
  }, 10000);
  if (!after.result.includes("test installation") || after.mode !== "ask") throw new Error(`after: ${JSON.stringify(after)}`);
  await waitFor("the reason shown", () => ui.eval(`document.querySelector(".installation-result")?.innerText.includes("test installation")`));
  if ((await modes()) !== "silent,ask*,notify") throw new Error(`the buttons show ${await modes()}`);
  // The failure is also a message in the notice tray, since "Update now" can be clicked
  // in the update notice too.
  const message = (await uiState()).notices.find((n) => n.topic === "installation" && n.text.includes("test installation"));
  if (!message) throw new Error(`no installation message: ${JSON.stringify((await uiState()).notices)}`);
  if ((await uiState()).noticeOrder.find((s) => s.id === message.id)?.placement !== "tray") throw new Error("the message is not in the tray");
  await command({ cmd: "dismiss_notice", id: message.id });
  await command({ cmd: "installation", action: { do: "dismiss" } });
  await command({ cmd: "set_settings_open", open: false });
  rmSync(installation, { recursive: true, force: true });
});
