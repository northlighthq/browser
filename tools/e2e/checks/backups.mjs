// Backups: the snapshots that restore a damaged state file at start, and the encrypted
// export and its import into another profile.
//
// Order: near the end, while the browser is stopped and started again around them.
// `settingsDamaged` runs while the browser is stopped, after a start and a clean exit
// took a snapshot of the settings as they are; `settingsRestored` right after the next
// start. `exported` needs the saved login of passwords.mjs and its keyring, which
// `vaultPassword` unlocks; it bookmarks a page and removes the bookmark again.
// `freshProfile` needs the browser stopped and starts it on a second throwaway profile,
// where `wrongPassphrase` and `importStaged` run; `importedAfterRestart` runs after the
// next stop and start there; `backToProfile` needs the browser stopped, removes the
// second profile and points the next start at the suite's profile again.

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin, loginPassword, loginUser, privateToken, vaultPassword } from "../lib/fixtures.mjs";
import { child, profile, stderr, windows, waitFor, check, step, relaunch, ui, uiState, command, useProfile, noticeMatching, dismissNotices } from "../lib/harness.mjs";
import { clipboardText, passwordsKeyring, unlockPasswords } from "./passwords.mjs";

// The page bookmarked for the export: its address is unique, so finding it in the backup
// file means the file holds it in plain form. A function: `origin` is known only once
// the fixtures run.
const bookmarkMark = `backup=${Math.random().toString(16).slice(2, 12)}`;
const bookmarked = () => `${origin}/one.html?${bookmarkMark}`;
const passphrase = `Backup-${Math.random().toString(16).slice(2, 12)}-phrase`;

let damaged = null;
let snapshotSettings = null;
let exportedPath = null;
let suiteProfile = null;

const stopped = () => {
  if (child.exitCode === null && child.signalCode === null) throw new Error("the browser is still running");
};

const backupsState = async () => {
  await command({ cmd: "set_settings_open", open: true });
  return waitFor("the backups state", async () => (await uiState()).backups);
};

const closeSettings = () => command({ cmd: "set_settings_open", open: false });

/** Every file under `dir` holding one of `texts` in UTF-8 or UTF-16, relative to it. */
const filesWith = (dir, texts) => {
  const needles = texts.flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = [];
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const path = join(d, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(dir.length + 1));
    }
  };
  walk(dir);
  return hits;
};

const newestSnapshot = () => {
  const dir = join(profile, "backups", "snapshots");
  const times = existsSync(dir) ? readdirSync(dir).filter((n) => /^[0-9]+$/.test(n)).sort((a, b) => Number(b) - Number(a)) : [];
  return times.length ? join(dir, times[0]) : null;
};

export const settingsDamaged = check("a snapshot holds the settings, and the settings file is damaged while the browser is stopped", async () => {
  stopped();
  const snapshot = newestSnapshot();
  if (!snapshot) throw new Error("no snapshot was taken");
  snapshotSettings = JSON.parse(readFileSync(join(snapshot, "settings.json"), "utf8"));
  if (!Array.isArray(snapshotSettings.containers)) throw new Error("the snapshot's settings hold no containers");
  // Nothing a private tab saw, and no saved password, is in a snapshot.
  const hits = filesWith(join(profile, "backups"), [privateToken, loginPassword, vaultPassword, loginUser]);
  if (hits.length) throw new Error(`found in backups/${hits.join(", backups/")}`);
  damaged = `{"search": "duck_duck_go", "damaged-${Math.random().toString(16).slice(2, 10)}`;
  writeFileSync(join(profile, "settings.json"), damaged);
});

export const settingsRestored = check("damaged settings are reported at start and restored from the newest snapshot, the damaged file kept", async () => {
  const file = join(profile, "settings.json");
  await waitFor("the restore logged", () => /warning: settings\.json could not be read \(.+\); it was restored from the snapshot of /.test(stderr));
  const now = JSON.parse(readFileSync(file, "utf8"));
  if (JSON.stringify(now) !== JSON.stringify(snapshotSettings)) {
    throw new Error(`the settings are ${JSON.stringify(now).slice(0, 200)}, not the snapshot's`);
  }
  const broken = join(profile, "backups", "broken");
  const kept = existsSync(broken) ? readdirSync(broken).filter((n) => readFileSync(join(broken, n), "utf8") === damaged) : [];
  if (kept.length !== 1) throw new Error(`the damaged file is kept ${kept.length} times`);
  const notice = await waitFor("the notice", () => noticeMatching("Settings.json could not be read"));
  if (!notice.text.startsWith("Settings.json could not be read") || !notice.text.includes("restored from the snapshot of")) {
    throw new Error(`the notice says: ${notice.text}`);
  }
  try {
    const shown = await backupsState();
    if (!shown.atStart.some((m) => m.includes("settings.json could not be read"))) throw new Error(`Backups shows ${JSON.stringify(shown.atStart)}`);
    if (!shown.snapshots.length) throw new Error("no snapshot listed");
  } finally {
    await closeSettings();
  }
});

// Whether only the user can read `path`. Windows has no file modes (Node reports 0o666
// for every file): there the file must have an access control list of its own, which
// inherits nothing from the folder and grants only the user and SYSTEM.
const privateToUser = (path) => {
  if (!windows) return (statSync(path).mode & 0o077) === 0;
  const script = "$a = Get-Acl -LiteralPath $env:BACKUP_FILE; $s = [System.Security.Principal.SecurityIdentifier];"
    + " $a.AreAccessRulesProtected; $a.Access | ForEach-Object { $_.IdentityReference.Translate($s).Value }";
  const out = execFileSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", script],
    { env: { ...process.env, BACKUP_FILE: path }, encoding: "utf8" }).trim().split(String.fromCharCode(10)).map((l) => l.trim());
  const user = execFileSync("powershell", ["-NoProfile", "-NonInteractive", "-Command",
    "[System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value"], { encoding: "utf8" }).trim();
  const [protectedList, ...sids] = out;
  return protectedList === "True" && sids.length > 0 && sids.every((sid) => sid === user || sid === "S-1-5-18");
};

export const exported = check("a backup is exported with a passphrase into the download folder, and holds no password, user name or address in plain form", async () => {
  const s = await uiState();
  const tab = s.tabs.find((t) => t.id === s.active);
  await command({ cmd: "navigate", input: bookmarked() });
  await waitFor("the page", async () => (await uiState()).tabs.find((t) => t.id === tab.id)?.url === bookmarked());
  await command({ cmd: "toggle_bookmark", id: tab.id });
  await waitFor("bookmarked", async () => (await uiState()).tabs.find((t) => t.id === tab.id)?.bookmarked);
  await waitFor("the bookmark saved", () => readFileSync(join(profile, "settings.json"), "utf8").includes(bookmarked()));
  try {
    const keyring = await passwordsKeyring();
    if (!keyring) throw new Error("no passwords keyring to export");
    await backupsState();
    // Too short a passphrase is refused before anything is read.
    await command({ cmd: "backups", action: { do: "export", passphrase: "short" } });
    await waitFor("the refusal", async () => /at least 12/.test((await uiState()).backups?.error ?? ""));
    await command({ cmd: "backups", action: { do: "export", passphrase } });
    exportedPath = await waitFor("exported", async () => (await uiState()).backups?.exported, 60000);
    const shown = (await uiState()).backups;
    if (shown.recoveryCode) throw new Error("a recovery code was made for a passphrase export");
    const bytes = readFileSync(exportedPath);
    if (!bytes.subarray(0, 8).equals(Buffer.from("NLBACKUP"))) throw new Error("the file does not start as a backup");
    if (!privateToUser(exportedPath)) throw new Error("the backup file can be read by others");
    const plain = [loginPassword, loginUser, vaultPassword, bookmarked(), "one.html?backup="]
      .filter((t) => bytes.includes(Buffer.from(t)) || bytes.includes(Buffer.from(t, "utf16le")));
    if (plain.length) throw new Error(`the backup holds in plain form: ${plain.join(", ")}`);
  } finally {
    await closeSettings();
    await command({ cmd: "toggle_bookmark", id: tab.id });
    await waitFor("the bookmark removed", async () => !(await uiState()).tabs.find((t) => t.id === tab.id)?.bookmarked);
  }
});

export const exportedWithRecoveryCode = check("a backup protected by a recovery code shows the code only on the page, copies it, and opens with it", async () => {
  let path = null;
  try {
    await backupsState();
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.textContent.includes("Import & backups")).click(); true`);
    await waitFor("the Import & backups category", () => ui.eval("!!document.querySelector('#backup-export')"));
    await command({ cmd: "backups", action: { do: "export" } });
    path = await waitFor("exported", async () => (await uiState()).backups?.exported, 60000);
    const code = await waitFor("the code shown", () => ui.eval(`document.querySelector(".backups-code code")?.textContent ?? null`));
    if (!/^([0-9A-Z]{4}-){6}[0-9A-Z]{4}$/.test(code)) throw new Error(`code: ${code}`);
    // Like a vault card's code, it never travels in the state the page keeps.
    if (JSON.stringify(await uiState()).includes(code)) throw new Error("the code is in the UI state");
    await command({ cmd: "backups", action: { do: "copy_code" } });
    // It opens the file, typed as people do.
    await command({ cmd: "backups", action: { do: "choose", path } });
    await waitFor("chosen", async () => (await uiState()).backups?.chosen);
    await command({ cmd: "backups", action: { do: "check", secret: code.toLowerCase() } });
    const summary = await waitFor("opened with the code", async () => (await uiState()).backups?.checked, 60000);
    if (summary.keyrings < 1) throw new Error(`the summary: ${JSON.stringify(summary)}`);
    await command({ cmd: "backups", action: { do: "cancel" } });
    await command({ cmd: "backups", action: { do: "dismiss_code" } });
    await waitFor("the code gone", () => ui.eval(`!document.querySelector(".backups-code")`));
    await closeSettings();
    const clip = await clipboardText();
    if (clip !== code) throw new Error(`the clipboard holds ${JSON.stringify(clip)}`);
  } finally {
    await closeSettings();
    if (path) rmSync(path, { force: true });
  }
  if (existsSync(join(profile, "backups", "import"))) throw new Error("opening the backup staged it");
});

// Not a check: starts the browser on a second, empty throwaway profile (with the
// suite's filter lists, so nothing is downloaded, and settings, so the first-run flow
// does not cover the window).
export const freshProfile = step(async () => {
  stopped();
  const fresh = mkdtempSync(join(tmpdir(), "browser-e2e-import-"));
  cpSync(join(profile, "filter-lists"), join(fresh, "filter-lists"), { recursive: true });
  writeFileSync(join(fresh, "settings.json"), "{}");
  suiteProfile = useProfile(fresh);
  await relaunch(bookmarked());
});

/** The names of the profile's files and directories outside Chromium's own, with sizes. */
const profileFiles = () => {
  const own = ["settings.json", "site-permissions.json", "plugins", "vault", "passwords", "sealed", "backups"];
  const listed = [];
  const walk = (dir, rel) => {
    if (!existsSync(dir)) return;
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path, `${rel}${e.name}/`);
      else listed.push(`${rel}${e.name}:${readFileSync(path).length}`);
    }
  };
  for (const name of own) {
    const path = join(profile, name);
    if (!existsSync(path)) continue;
    if (statSync(path).isDirectory()) walk(path, `${name}/`);
    else listed.push(`${name}:${readFileSync(path).length}`);
  }
  return listed.sort();
};

export const wrongPassphrase = check("a backup opened with a wrong passphrase is refused and changes nothing", async () => {
  if ((await uiState()).tabs.some((t) => t.bookmarked)) throw new Error("the new profile already has the bookmark");
  const before = profileFiles();
  try {
    await backupsState();
    await command({ cmd: "backups", action: { do: "choose", path: exportedPath } });
    await waitFor("chosen", async () => (await uiState()).backups?.chosen);
    await command({ cmd: "backups", action: { do: "check", secret: `${passphrase}x` } });
    const error = await waitFor("the refusal", async () => (await uiState()).backups?.error, 60000);
    if (!/passphrase|recovery code/i.test(error)) throw new Error(`the refusal says: ${error}`);
    const shown = (await uiState()).backups;
    if (shown.checked || shown.staged) throw new Error(`after a wrong passphrase: ${JSON.stringify(shown)}`);
    // A confirmation without an opened backup stages nothing either.
    await command({ cmd: "backups", action: { do: "confirm" } }).catch(() => {});
  } finally {
    await closeSettings();
  }
  if (existsSync(join(profile, "backups", "import"))) throw new Error("something was staged");
  const after = profileFiles().filter((f) => !f.startsWith("backups/snapshots/"));
  const unchanged = before.filter((f) => !f.startsWith("backups/snapshots/"));
  if (JSON.stringify(after) !== JSON.stringify(unchanged)) {
    throw new Error(`the profile changed:\n        before ${unchanged.join(" ")}\n        after  ${after.join(" ")}`);
  }
});

export const importStaged = check("the right passphrase shows what the backup holds and stages it for the next start", async () => {
  try {
    await backupsState();
    await command({ cmd: "backups", action: { do: "choose", path: exportedPath } });
    await waitFor("chosen", async () => (await uiState()).backups?.chosen);
    await command({ cmd: "backups", action: { do: "check", secret: passphrase } });
    const summary = await waitFor("the summary", async () => (await uiState()).backups?.checked, 60000);
    if (summary.bookmarks < 1 || summary.keyrings < 1 || summary.loginStores < 1) throw new Error(`the summary: ${JSON.stringify(summary)}`);
    await command({ cmd: "backups", action: { do: "confirm" } });
    await waitFor("staged", async () => (await uiState()).backups?.staged, 30000);
  } finally {
    await closeSettings();
  }
  if (!existsSync(join(profile, "backups", "import"))) throw new Error("nothing was staged");
  // Staged only: the profile in use is not changed before the next start.
  const vault = join(profile, "vault");
  if (existsSync(vault) && readdirSync(vault).some((n) => n.endsWith(".keyring"))) {
    throw new Error("the keyrings were put in place while the browser runs");
  }
});

// Not a check: starts the browser again on the second profile, on the bookmarked page.
export const restartImported = step(() => relaunch(bookmarked()));

export const importedAfterRestart = check("after the next start the imported profile has the bookmark and the saved login", async () => {
  await waitFor("the import logged", () => stderr.includes("warning: the imported backup is in place"));
  const s = await waitFor("the bookmarked page", async () => {
    const st = await uiState();
    return st.tabs.some((t) => t.url === bookmarked()) && st;
  });
  if (!s.tabs.find((t) => t.url === bookmarked()).bookmarked) throw new Error("the bookmark did not come back");
  if (existsSync(join(profile, "backups", "import"))) throw new Error("the stage is still there");
  const replaced = join(profile, "backups", "replaced");
  if (!existsSync(replaced) || !readdirSync(replaced).length) throw new Error("what the import replaced was not kept");
  const keyring = await waitFor("the passwords keyring", passwordsKeyring);
  await unlockPasswords(keyring.id);
  await command({ cmd: "passwords", action: { do: "show_logins", open: true } });
  try {
    await waitFor("the login listed", async () => (await uiState()).passwords.logins?.some((l) => l.site === "127.0.0.1" && l.username === loginUser));
  } finally {
    await command({ cmd: "passwords", action: { do: "show_logins", open: false } });
    await command({ cmd: "passwords", action: { do: "lock" } });
  }
});

// Not a check: with the browser stopped, removes the second profile and the exported
// file, and points the next start at the suite's profile again.
export const backToProfile = step(() => {
  stopped();
  if (!suiteProfile) throw new Error("no second profile was started");
  rmSync(useProfile(suiteProfile), { recursive: true, force: true });
  suiteProfile = null;
  if (exportedPath) rmSync(exportedPath, { force: true });
});
