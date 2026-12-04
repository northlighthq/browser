// The D-Bus bus the browser sends file chooser requests to (`--portal-bus`), so no check
// ever reaches the desktop's real portal, which would open a chooser on the user's
// screen and wait for them.
//
// With dbus-daemon installed, the bus is a private one whose configuration lists no
// service directories: nothing on it is started on demand, so the desktop's
// xdg-desktop-portal never runs there. The fake portal (fixtures/portal/fake_portal.py)
// joins it only when a check starts it. Without dbus-daemon, the address names a socket
// that does not exist, which the browser treats as a missing portal as well.

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { findProgram } from "./harness.mjs";

const fakePortalScript = resolve(dirname(new URL(import.meta.url).pathname), "../fixtures/portal/fake_portal.py");

let dir = null;
let daemon = null;
/** The bus address passed to the browser; set by `startPortalBus`. */
export let portalBus = null;
/** Why no private bus runs (no dbus-daemon), or null when it runs. */
export let portalBusMissing = null;

/** Starts the private bus, or chooses an address with nothing behind it. */
export async function startPortalBus() {
  dir = mkdtempSync(join(tmpdir(), "browser-e2e-bus-"));
  if (!findProgram("dbus-daemon")) {
    portalBusMissing = "dbus-daemon is not installed";
    portalBus = `unix:path=${join(dir, "no-bus")}`;
    return;
  }
  const config = join(dir, "bus.conf");
  writeFileSync(config, `<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=${dir}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
`);
  daemon = spawn("dbus-daemon", [`--config-file=${config}`, "--nofork", "--print-address=1"], { stdio: ["ignore", "pipe", "inherit"] });
  portalBus = await new Promise((resolveAddress, reject) => {
    let out = "";
    const timer = setTimeout(() => reject(new Error("dbus-daemon printed no address within 5 s")), 5000);
    daemon.stdout.on("data", (d) => {
      out += d;
      const line = out.split("\n")[0];
      if (out.includes("\n") && line) {
        clearTimeout(timer);
        resolveAddress(line.trim());
      }
    });
    daemon.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`dbus-daemon exited with ${code}`));
    });
  });
}

export function stopPortalBus() {
  daemon?.kill("SIGTERM");
  if (dir) rmSync(dir, { recursive: true, force: true });
}

/**
 * Starts the fake portal on the private bus, answering each request with the JSON in
 * `answerFile` (see fake_portal.py). Returns { requests, stop }: `requests` collects the
 * requests it got. Throws with the reason when the bus or Python's GObject bindings are
 * missing.
 */
export async function startFakePortal(answerFile) {
  if (portalBusMissing) throw new Error(portalBusMissing);
  if (!findProgram("python3")) throw new Error("python3 is not installed");
  const child = spawn("python3", ["-I", fakePortalScript, portalBus, answerFile], { stdio: ["ignore", "pipe", "pipe"] });
  const requests = [];
  let stderr = "";
  child.stderr.on("data", (d) => { stderr += d; });
  await new Promise((resolveReady, reject) => {
    let out = "";
    const timer = setTimeout(() => reject(new Error(`the fake portal did not start within 10 s: ${stderr.trim()}`)), 10000);
    child.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(stderr.includes("No module named 'gi'")
        ? "Python's GObject bindings (python-gobject / python3-gi) are not installed"
        : `the fake portal exited with ${code}: ${stderr.trim()}`));
    });
    child.stdout.on("data", (d) => {
      out += d;
      let at;
      while ((at = out.indexOf("\n")) >= 0) {
        const line = out.slice(0, at);
        out = out.slice(at + 1);
        if (line === "ready") {
          clearTimeout(timer);
          resolveReady();
        } else if (line) {
          requests.push(JSON.parse(line));
        }
      }
    });
  });
  return {
    requests,
    stop: () => {
      child.removeAllListeners("exit");
      child.kill("SIGTERM");
    },
  };
}

/** Writes the fake portal's next answer. */
export function answerWith(answerFile, answer) {
  if (answer === null) {
    if (existsSync(answerFile)) rmSync(answerFile);
  } else {
    writeFileSync(answerFile, JSON.stringify(answer));
  }
}
