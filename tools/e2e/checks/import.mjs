// Importing from another browser: a Chromium-like and a Firefox-like profile, written
// by these checks into the home the browser was started with
// (`--import-sources-home`, lib/harness.mjs), are imported through the settings'
// commands. Never the user's own browsers, and never the system keyring: the Chromium
// fixture stores its values the way Chromium does without a keyring (`v10`).
//
// Order: after the passwords checks, which set up the Passwords keyring and leave it
// unlocked. The checks put back the search engine (DuckDuckGo), the download folder
// and the workspaces; they leave the imported bookmarks, logins and the cookies of
// the fixture's sites (`import-*.test`, which nothing else uses).
// `importedTabsAfterRestart` runs later, just before the session-restore checks: it
// imports the Chromium fixture's tabs again, restarts the browser cleanly, restores
// the session with the vault's password and deletes the imported workspace.
//
// The fixtures are written with `node:sqlite`, which needs Node 22.13 or later without
// a flag.

import { createCipheriv, createHash, pbkdf2Sync, randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { hostname } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { check, command, importHome, profile, relaunch, ui, uiState, waitFor } from "../lib/harness.mjs";
import { origin } from "../lib/fixtures.mjs";
import { closeCleanly, restoreWithUnlock } from "./restore.mjs";

const chromeLogin = { user: "chrome-user", password: "chrome-imported-pw-5f1c" };
const firefoxLogin = { user: "firefox-user", password: "firefox-imported-pw-9a2e" };
const firefoxPrimary = "ff-primary-e2e";
const cookieValue = "chrome-cookie-value-77d0";
const syncAccount = "e2e-sync-account-3b8e";

const importState = () => ui.eval("JSON.stringify(globalThis.importState ?? null)").then(JSON.parse);
const importCommand = async (action) => {
  const answer = await command({ cmd: "import", action });
  if (String(answer).startsWith("ERR")) return answer;
  return null;
};
const idle = () => waitFor("import idle", async () => { const s = await importState(); return s && !s.busy && s; });

/** Runs `inside` with the settings open on the "Import & backups" category, and closes them. */
const inImportSettings = async (inside) => {
  await command({ cmd: "set_settings_open", open: true });
  try {
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.innerText.trim().split("\\n")[0] === "Import & backups").click()`);
    return await inside();
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
};
const textOf = (selector) => ui.eval(`document.querySelector(${JSON.stringify(selector)})?.innerText ?? ""`);

// ---------------------------------------------------------------------------
// Chromium: values sealed as Chromium does without a keyring (`v10`, the documented
// "peanuts" key), times in microseconds since 1601.
// ---------------------------------------------------------------------------

const v10 = (plain) => {
  const key = pbkdf2Sync("peanuts", "saltysalt", 1, 16, "sha1");
  const cipher = createCipheriv("aes-128-cbc", key, Buffer.alloc(16, " "));
  return Buffer.concat([Buffer.from("v10"), cipher.update(plain), cipher.final()]);
};
const chromiumTime = (unixSeconds) => (BigInt(unixSeconds) + 11644473600n) * 1000000n;
const inAYear = Math.floor(Date.now() / 1000) + 365 * 86400;

/** A session file (SNSS, version 3) with two normal windows. */
const snss = () => {
  const out = [];
  const i32 = (v) => { const b = Buffer.alloc(4); b.writeInt32LE(v); return b; };
  const command = (id, contents) => { const size = Buffer.alloc(2); size.writeUInt16LE(contents.length + 1); out.push(size, Buffer.from([id]), contents); };
  const ints = (id, values) => command(id, Buffer.concat(values.map(i32)));
  const pad = (b) => Buffer.concat([b, Buffer.alloc((4 - (b.length % 4)) % 4)]);
  const navigation = (tab, index, url, title) => {
    const units = Buffer.from(title, "utf16le");
    const payload = Buffer.concat([i32(tab), i32(index), i32(url.length), pad(Buffer.from(url)), i32(title.length), pad(units), i32(0), i32(0)]);
    command(6, Buffer.concat([i32(payload.length), payload]));
  };
  out.push(i32(0x53534e53), i32(3));
  ints(9, [1, 0]);
  ints(0, [1, 10]); ints(2, [10, 0]); navigation(10, 0, "https://import-chrome.test/one", "Imported one");
  ints(0, [1, 11]); ints(2, [11, 1]); navigation(11, 0, "https://import-chrome.test/two?q=1", "Imported two");
  ints(9, [2, 0]);
  ints(0, [2, 20]); ints(2, [20, 0]); navigation(20, 0, "https://import-chrome.test/three", "Imported three");
  command(255, Buffer.alloc(0));
  return Buffer.concat(out);
};

const writeChromium = () => {
  const root = join(importHome, ".config", "google-chrome");
  const dir = join(root, "Default");
  mkdirSync(join(dir, "Network"), { recursive: true });
  mkdirSync(join(dir, "Sessions"), { recursive: true });
  const downloads = join(importHome, "chrome-downloads");
  mkdirSync(downloads, { recursive: true });
  writeFileSync(join(root, "Local State"), JSON.stringify({ profile: { info_cache: { Default: { name: "Work" } } } }));
  writeFileSync(join(dir, "Preferences"), JSON.stringify({
    default_search_provider_data: { template_url_data: { short_name: "Startpage", url: "https://www.startpage.com/do/search?q={searchTerms}" } },
    download: { default_directory: downloads },
    homepage: "https://import-chrome.test/home",
    // Signed in with sync turned on: the removal card says sync may bring back what it
    // removes. The account is never shown.
    google: { services: { account_id: syncAccount, consented_to_sync: true } },
  }));
  writeFileSync(join(dir, "Bookmarks"), JSON.stringify({
    version: 1,
    roots: {
      bookmark_bar: { type: "folder", name: "Bookmarks bar", children: [
        { type: "url", name: "Imported bookmark", url: "https://import-chrome.test/bookmark" },
        { type: "folder", name: "Folder", children: [{ type: "url", name: "Nested", url: "https://import-chrome.test/nested" }] },
        { type: "url", name: "Script", url: "javascript:alert(1)" },
      ] },
      other: { type: "folder", name: "Other", children: [] },
      synced: { type: "folder", name: "Mobile", children: [] },
    },
  }));
  const logins = new DatabaseSync(join(dir, "Login Data"));
  logins.exec(`CREATE TABLE logins (origin_url VARCHAR NOT NULL, action_url VARCHAR, username_element VARCHAR,
    username_value VARCHAR, password_element VARCHAR, password_value BLOB, submit_element VARCHAR,
    signon_realm VARCHAR NOT NULL, date_created INTEGER NOT NULL, blacklisted_by_user INTEGER NOT NULL,
    scheme INTEGER NOT NULL, federation_url VARCHAR, id INTEGER PRIMARY KEY AUTOINCREMENT)`);
  logins.prepare(`INSERT INTO logins (origin_url, username_value, password_value, signon_realm, date_created,
    blacklisted_by_user, scheme) VALUES (?, ?, ?, ?, 0, 0, 0)`)
    .run("https://import-chrome.test/login", chromeLogin.user, v10(chromeLogin.password), "https://import-chrome.test/");
  logins.close();
  const cookies = new DatabaseSync(join(dir, "Network", "Cookies"));
  cookies.exec(`CREATE TABLE meta(key LONGVARCHAR NOT NULL UNIQUE PRIMARY KEY, value LONGVARCHAR);
    INSERT INTO meta VALUES ('version', '24');
    CREATE TABLE cookies(creation_utc INTEGER NOT NULL, host_key TEXT NOT NULL, top_frame_site_key TEXT NOT NULL,
      name TEXT NOT NULL, value TEXT NOT NULL, encrypted_value BLOB NOT NULL, path TEXT NOT NULL,
      expires_utc INTEGER NOT NULL, is_secure INTEGER NOT NULL, is_httponly INTEGER NOT NULL,
      last_access_utc INTEGER NOT NULL, has_expires INTEGER NOT NULL, is_persistent INTEGER NOT NULL,
      priority INTEGER NOT NULL, samesite INTEGER NOT NULL, source_scheme INTEGER NOT NULL,
      source_port INTEGER NOT NULL, last_update_utc INTEGER NOT NULL, source_type INTEGER NOT NULL,
      has_cross_site_ancestor INTEGER NOT NULL)`);
  const add = cookies.prepare(`INSERT INTO cookies VALUES (?, ?, ?, ?, '', ?, '/', ?, 1, 1, 0, 1, 1, 1, 1, 2, 443, 0, 0, 0)`);
  const sealed = (host, value) => v10(Buffer.concat([createHash("sha256").update(host).digest(), Buffer.from(value)]));
  const now = chromiumTime(Math.floor(Date.now() / 1000));
  add.run(now, ".import-chrome.test", "", "imported_sid", sealed(".import-chrome.test", cookieValue), chromiumTime(inAYear));
  // Partitioned (CHIPS): left out.
  add.run(now, "import-chrome.test", "https://other.test", "partitioned", sealed("import-chrome.test", "x"), chromiumTime(inAYear));
  cookies.close();
  writeFileSync(join(dir, "Sessions", "Session_13300000000000000"), snss());
  return { root, dir, downloads };
};

// ---------------------------------------------------------------------------
// Firefox: a key database protected by a primary password, its logins, bookmarks and
// the last session (mozlz4).
// ---------------------------------------------------------------------------

const derLength = (n) => (n < 0x80 ? [n] : n < 0x100 ? [0x81, n] : [0x82, n >> 8, n & 0xff]);
const tlv = (tag, body) => Buffer.concat([Buffer.from([tag, ...derLength(body.length)]), body]);
const seq = (...parts) => tlv(0x30, Buffer.concat(parts));
const oid = (hex) => tlv(0x06, Buffer.from(hex, "hex"));
const octets = (b) => tlv(0x04, b);
const int = (n) => { let hex = n.toString(16); if (hex.length % 2) hex = "0" + hex; if (parseInt(hex.slice(0, 2), 16) & 0x80) hex = "00" + hex; return tlv(0x02, Buffer.from(hex, "hex")); };
// 1.2.840.113549.1.5.13, 1.2.840.113549.1.5.12, 1.2.840.113549.2.9 and 2.16.840.1.101.3.4.1.42.
const PBES2 = "2a864886f70d01050d", PBKDF2 = "2a864886f70d01050c", HMAC_SHA256 = "2a864886f70d0209", AES256 = "60864801650304012a";
const KEY_ID = Buffer.from("f8000000000000000000000000000001", "hex");

/** `plain` encrypted as NSS does with PBES2 for `password`. */
const pbes2 = (globalSalt, password, plain) => {
  const salt = randomBytes(32), iv14 = randomBytes(14), iterations = 10000;
  const passwordKey = createHash("sha1").update(Buffer.concat([globalSalt, Buffer.from(password)])).digest();
  const key = pbkdf2Sync(passwordKey, salt, iterations, 32, "sha256");
  const cipher = createCipheriv("aes-256-cbc", key, Buffer.concat([Buffer.from([4, 14]), iv14]));
  const ct = Buffer.concat([cipher.update(plain), cipher.final()]);
  return seq(
    seq(oid(PBES2), seq(
      seq(oid(PBKDF2), seq(octets(salt), int(iterations), int(32), seq(oid(HMAC_SHA256), tlv(0x05, Buffer.alloc(0))))),
      seq(oid(AES256), octets(iv14)),
    )),
    octets(ct),
  );
};

/** A login field of logins.json encrypted with the profile's key. */
const loginField = (key, text) => {
  const iv = randomBytes(16);
  const cipher = createCipheriv("aes-256-cbc", key, iv);
  const ct = Buffer.concat([cipher.update(text), cipher.final()]);
  return seq(octets(KEY_ID), seq(oid(AES256), octets(iv)), octets(ct)).toString("base64");
};

/** `json` as a mozlz4 file: one LZ4 block of literals only. */
const mozlz4 = (json) => {
  const data = Buffer.from(json);
  const token = [];
  let rest = data.length;
  if (rest < 15) token.push(rest << 4);
  else { token.push(0xf0); rest -= 15; while (rest >= 255) { token.push(255); rest -= 255; } token.push(rest); }
  const size = Buffer.alloc(4); size.writeUInt32LE(data.length);
  return Buffer.concat([Buffer.from("mozLz40\0", "latin1"), size, Buffer.from(token), data]);
};

const writeFirefox = () => {
  const root = join(importHome, ".mozilla", "firefox");
  const dir = join(root, "e2e.default-release");
  mkdirSync(join(dir, "sessionstore-backups"), { recursive: true });
  writeFileSync(join(root, "profiles.ini"), "[Profile0]\nName=default-release\nIsRelative=1\nPath=e2e.default-release\nDefault=1\n");
  const globalSalt = randomBytes(20), key = randomBytes(32);
  const keys = new DatabaseSync(join(dir, "key4.db"));
  keys.exec("CREATE TABLE metaData (id PRIMARY KEY UNIQUE ON CONFLICT REPLACE, item1, item2); CREATE TABLE nssPrivate (id PRIMARY KEY UNIQUE ON CONFLICT ABORT, a11, a102)");
  keys.prepare("INSERT INTO metaData VALUES ('password', ?, ?)").run(globalSalt, pbes2(globalSalt, firefoxPrimary, Buffer.from("password-check")));
  keys.prepare("INSERT INTO nssPrivate VALUES (1, ?, ?)").run(pbes2(globalSalt, firefoxPrimary, key), KEY_ID);
  keys.close();
  writeFileSync(join(dir, "logins.json"), JSON.stringify({
    nextId: 2,
    logins: [{
      id: 1, hostname: "https://import-firefox.test", httpRealm: null, formSubmitURL: "https://import-firefox.test",
      encryptedUsername: loginField(key, firefoxLogin.user), encryptedPassword: loginField(key, firefoxLogin.password),
    }],
  }));
  const places = new DatabaseSync(join(dir, "places.sqlite"));
  places.exec(`CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR);
    CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER DEFAULT NULL, parent INTEGER,
      position INTEGER, title LONGVARCHAR, guid TEXT);
    INSERT INTO moz_places VALUES (1, 'https://import-firefox.test/bookmark', 'Firefox bookmark');
    INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 0, '', 'root________'), (2, 2, NULL, 1, 0, 'toolbar', 'toolbar_____'),
      (3, 1, 1, 2, 0, 'Firefox bookmark', 'bookmark0001');`);
  places.close();
  writeFileSync(join(dir, "sessionstore-backups", "recovery.jsonlz4"), mozlz4(JSON.stringify({
    windows: [{ tabs: [{ entries: [{ url: "https://import-firefox.test/tab", title: "Firefox tab" }], index: 1 }] }],
  })));
  return { root, dir };
};

// ---------------------------------------------------------------------------

/** What `choose` reviews and starts: the profile listed for `browser`. */
const profileOf = async (browser) => {
  await importCommand({ do: "scan" });
  const state = await waitFor(`${browser} listed`, async () => {
    const s = await importState();
    return s?.scanned && !s.busy && s.profiles.some((p) => p.browser === browser) && s;
  });
  return state.profiles.find((p) => p.browser === browser);
};

const settingsFile = () => JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));

/** Every file of the throwaway profile that holds `text` as plain bytes. */
const filesHolding = (text) => {
  const needle = Buffer.from(text), found = [];
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      let info;
      try { info = statSync(path); } catch { continue; }
      if (info.isDirectory()) walk(path);
      else if (info.isFile() && info.size < 64 * 1024 * 1024) {
        try { if (readFileSync(path).includes(needle)) found.push(path); } catch { /* removed meanwhile */ }
      }
    }
  };
  walk(profile);
  return found;
};

export const chromiumProfile = check("a closed Chromium profile is imported after review, and its secrets removed on request", async () => {
  const fixture = writeChromium();
  const workspacesBefore = (await uiState()).workspaces.map((w) => w.id);
  const chrome = await profileOf("Google Chrome");
  if (chrome.name !== "Work") throw new Error(`profile name ${chrome.name}`);
  const everything = { profile: chrome.key, bookmarks: true, passwords: true, tabs: true, cookies: true, settings: true };

  // Running: the lock names a live process of this machine (this test).
  const lock = join(fixture.root, "SingletonLock");
  symlinkSync(`${hostname()}-${process.pid}`, lock);
  await importCommand({ do: "review", ...everything });
  const held = await waitFor("review while running", async () => { const s = await idle(); return s.review && s; });
  if (!held.review.held?.includes("running")) throw new Error(`not seen as running: ${JSON.stringify(held.review)}`);
  if (!held.review.plan.some((l) => l.includes("Login Data"))) throw new Error(`plan: ${JSON.stringify(held.review.plan)}`);
  await importCommand({ do: "start" });
  const refused = await waitFor("start refused", async () => { const s = await idle(); return s.error && s; });
  if (!refused.error.includes("running")) throw new Error(`error: ${refused.error}`);
  if (refused.done) throw new Error("imported while the browser ran");
  rmSync(lock);

  await importCommand({ do: "review", ...everything });
  const review = await waitFor("review", async () => { const s = await idle(); return s.review && !s.review.held && s; });
  if (review.review.primaryPassword) throw new Error("a Chromium profile asked for a primary password");
  await importCommand({ do: "start" });
  const done = await waitFor("imported", async () => { const s = await idle(); return s.done && !s.done.finishing && s.done; }, 30000);
  const text = done.lines.join("\n");
  for (const expected of ["Bookmarks: 2 added", "Passwords: 1 saved", "1 cookie set", "Open tabs: 3 tabs", "Search engine: Startpage", "Download folder: set to"]) {
    if (!text.includes(expected)) throw new Error(`no "${expected}" in: ${text}`);
  }
  if (text.includes(chromeLogin.password) || text.includes(cookieValue)) throw new Error("the summary shows a secret");

  // Bookmarks: after the user's own, the script left out.
  const saved = settingsFile();
  const urls = (saved.bookmarks ?? []).map((b) => b.url);
  if (!urls.includes("https://import-chrome.test/bookmark") || !urls.includes("https://import-chrome.test/nested")) throw new Error(`bookmarks: ${urls}`);
  if (urls.some((u) => u.startsWith("javascript:"))) throw new Error("a javascript: bookmark was imported");
  if (saved.search !== "startpage" || saved.download_dir !== fixture.downloads) throw new Error(`settings: ${saved.search} ${saved.download_dir}`);

  // Tabs: unloaded, in a new workspace, one group per window.
  const state = await uiState();
  const workspace = state.workspaces.find((w) => !workspacesBefore.includes(w.id));
  if (workspace?.name !== "From Google Chrome") throw new Error(`workspace ${JSON.stringify(workspace)}`);
  if (state.activeWorkspace === workspace.id) throw new Error("switched to the imported workspace");
  const tabs = state.tabs.filter((t) => t.workspace === workspace.id);
  if (tabs.map((t) => t.url).join(" ") !== "https://import-chrome.test/one https://import-chrome.test/two?q=1 https://import-chrome.test/three") {
    throw new Error(`tabs: ${JSON.stringify(tabs.map((t) => t.url))}`);
  }
  if (new Set(tabs.map((t) => t.group)).size !== 2 || tabs.some((t) => t.group === null)) throw new Error("not one group per window");

  // Cookies: in the default session's store.
  const { cookies } = await ui.send("Network.getCookies", { urls: ["https://import-chrome.test/"] });
  const cookie = cookies.find((c) => c.name === "imported_sid");
  if (!cookie || cookie.value !== cookieValue || cookie.domain !== ".import-chrome.test" || !cookie.httpOnly || !cookie.secure) {
    throw new Error(`cookie: ${JSON.stringify(cookie)}`);
  }
  if (cookies.some((c) => c.name === "partitioned")) throw new Error("a partitioned cookie was imported");

  // The password is sealed: listed by site, and nowhere in the profile as plain text.
  await command({ cmd: "passwords", action: { do: "show_logins", open: true } });
  await waitFor("imported login listed", async () => (await uiState()).passwords.logins?.some((l) => l.site === "import-chrome.test" && l.username === chromeLogin.user));
  await command({ cmd: "passwords", action: { do: "show_logins", open: false } });
  const plain = filesHolding(chromeLogin.password);
  if (plain.length) throw new Error(`the imported password is readable in ${plain.join(", ")}`);

  // Removing the imported secrets from the source, once asked. The card says sync is on
  // (the fixture's preferences say so), and that removing cookies removes all of them.
  if (!done.offerPasswords || !done.offerCookies) throw new Error(`removal not offered: ${JSON.stringify(done)}`);
  if (done.sync !== "on") throw new Error(`sync not seen: ${JSON.stringify(done.sync)}`);
  if (!review.review.plan.some((l) => l.startsWith("Sync:") && l.includes("Preferences"))) throw new Error(`the review does not list the sync check: ${JSON.stringify(review.review.plan)}`);
  await inImportSettings(async () => {
    const card = await waitFor("the removal card", async () => { const t = await textOf(".import-clean"); return t && t; });
    for (const expected of ["has sync turned on", "may bring back what you remove", "removes all cookies of this Google Chrome profile, not only the ones you imported", "signs you out of every site in Google Chrome"]) {
      if (!card.includes(expected)) throw new Error(`the card does not say "${expected}": ${card}`);
    }
    if (card.includes(syncAccount)) throw new Error("the card shows the account");
    await ui.eval(`document.getElementById("import-clean-cookies").click()`);
    const confirm = await waitFor("the confirmation", async () => { const t = await textOf(".import-confirm"); return t && t; });
    for (const expected of ["Remove all cookies from this Google Chrome profile, not only the imported ones?", "signs you out of every site in Google Chrome"]) {
      if (!confirm.includes(expected)) throw new Error(`the confirmation does not say "${expected}": ${confirm}`);
    }
    await ui.eval(`[...document.querySelectorAll(".import-confirm button")].find((b) => b.innerText.trim() === "Keep them").click()`);
    await waitFor("the confirmation closed", async () => !(await textOf(".import-confirm")));
  });
  await importCommand({ do: "clean", passwords: true, cookies: true });
  const cleaned = await waitFor("removed", async () => { const s = await idle(); return s.done?.cleaned && s.done; });
  if (!cleaned.cleaned.some((f) => f.includes("Login Data"))) throw new Error(`cleaned: ${JSON.stringify(cleaned.cleaned)}`);
  const left = new DatabaseSync(join(fixture.dir, "Login Data"), { readOnly: true });
  const rows = left.prepare("SELECT COUNT(*) AS n FROM logins").get().n;
  left.close();
  if (rows !== 0) throw new Error(`${rows} logins left in the source`);
  const leftBytes = readFileSync(join(fixture.dir, "Login Data"));
  if (leftBytes.includes(Buffer.from(chromeLogin.user))) throw new Error("the removed login is still in the file");

  // Put back what the import changed.
  await importCommand({ do: "close" });
  await command({ cmd: "delete_workspace", id: workspace.id });
  await command({ cmd: "set_search_engine", engine: "duck_duck_go" });
  await command({ cmd: "set_download_dir", path: null });
  await waitFor("put back", async () => {
    const s = await uiState();
    return s.settings.search === "duck_duck_go" && !s.settings.customDownloadDir && !s.workspaces.some((w) => w.id === workspace.id);
  });
});

export const firefoxProfile = check("a Firefox profile with a primary password is imported only with it", async () => {
  writeFirefox();
  const workspacesBefore = (await uiState()).workspaces.map((w) => w.id);
  const firefox = await profileOf("Firefox");
  await importCommand({ do: "review", profile: firefox.key, bookmarks: true, passwords: true, tabs: true, cookies: false, settings: false });
  const review = await waitFor("review", async () => { const s = await idle(); return s.review && s.review; });
  if (!review.primaryPassword) throw new Error("the primary password was not asked for");
  if (review.plan.some((l) => l.startsWith("Cookies"))) throw new Error("cookies are read without being chosen");

  await importCommand({ do: "start" });
  const missing = await waitFor("start without it", async () => { const s = await idle(); return s.error && s.error; });
  if (!missing.includes("primary password")) throw new Error(`error: ${missing}`);
  await importCommand({ do: "start", primary_password: "not it" });
  const wrong = await waitFor("start with a wrong one", async () => { const s = await idle(); return s.error?.includes("not the primary password") && s; });
  if (wrong.done) throw new Error("imported with a wrong primary password");

  await importCommand({ do: "start", primary_password: firefoxPrimary });
  const done = await waitFor("imported", async () => { const s = await idle(); return s.done && !s.done.finishing && s.done; }, 30000);
  const text = done.lines.join("\n");
  for (const expected of ["Bookmarks: 1 added", "Passwords: 1 saved", "Open tabs: 1 tab"]) {
    if (!text.includes(expected)) throw new Error(`no "${expected}" in: ${text}`);
  }
  if (done.offerCookies) throw new Error("cookie removal offered without cookies imported");
  // No sync in the fixture's settings: the general caveat, and nothing about cookies.
  if (done.sync !== null) throw new Error(`sync seen: ${JSON.stringify(done.sync)}`);
  await inImportSettings(async () => {
    const card = await waitFor("the removal card", async () => { const t = await textOf(".import-clean"); return t && t; });
    if (!card.includes("If Firefox syncs with an account, sync may bring back what you remove")) throw new Error(`no general sync caveat: ${card}`);
    if (card.includes("has sync turned on") || card.includes("signs you out")) throw new Error(`the card says more than it knows: ${card}`);
  });
  await command({ cmd: "passwords", action: { do: "show_logins", open: true } });
  await waitFor("imported login listed", async () => (await uiState()).passwords.logins?.some((l) => l.site === "import-firefox.test" && l.username === firefoxLogin.user));
  await command({ cmd: "passwords", action: { do: "show_logins", open: false } });
  if (filesHolding(firefoxLogin.password).length) throw new Error("the imported password is readable in the profile");

  await importCommand({ do: "close" });
  const workspace = (await uiState()).workspaces.find((w) => !workspacesBefore.includes(w.id));
  if (workspace?.name !== "From Firefox") throw new Error(`workspace ${JSON.stringify(workspace)}`);
  await command({ cmd: "delete_workspace", id: workspace.id });
  await waitFor("workspace removed", async () => !(await uiState()).workspaces.some((w) => w.id === workspace.id));
});

export const startNeedsReview = check("an import starts only after a review", async () => {
  // Pages have no bridge (security.noBridgeInWebContent); the UI page's own command is
  // the only way in, and it refuses a start that no review preceded.
  await importCommand({ do: "close" });
  await importCommand({ do: "start" });
  const s = await waitFor("start refused", async () => { const s = await idle(); return s.error && s; });
  if (!/review/i.test(s.error)) throw new Error(`error: ${s.error}`);
  if (s.done) throw new Error("something was imported");
});

export const importedTabsAfterRestart = check("imported tabs and their workspace come back after a restart, asleep", async () => {
  // The Chromium fixture's session is still there (chromiumProfile). Sessions earlier
  // runs left are discarded first, so the one restored below is the import's.
  if ((await uiState()).sessionRestore.offer) {
    await command({ cmd: "restore_session", answer: "discard" });
    await waitFor("earlier sessions discarded", async () => (await uiState()).sessionRestore.offer === null);
  }
  const workspacesBefore = (await uiState()).workspaces.map((w) => w.id);
  const chrome = await profileOf("Google Chrome");
  await importCommand({ do: "review", profile: chrome.key, bookmarks: false, passwords: false, tabs: true, cookies: false, settings: false });
  await waitFor("review", async () => { const s = await idle(); return s.review && !s.review.held && s; });
  await importCommand({ do: "start" });
  const done = await waitFor("imported", async () => { const s = await idle(); return s.done && !s.done.finishing && s.done; }, 30000);
  if (!done.lines.join("\n").includes("Open tabs: 3 tabs")) throw new Error(`lines: ${JSON.stringify(done.lines)}`);
  await importCommand({ do: "close" });
  const imported = (await uiState()).workspaces.find((w) => !workspacesBefore.includes(w.id));
  if (imported?.name !== "From Google Chrome") throw new Error(`workspace ${JSON.stringify(imported)}`);
  const urls = ["https://import-chrome.test/one", "https://import-chrome.test/two?q=1", "https://import-chrome.test/three"];

  await closeCleanly();
  await relaunch(`${origin}/one.html`);
  await waitFor("the offer", async () => (await uiState()).sessionRestore.offer);
  await restoreWithUnlock();
  const s = await waitFor("imported tabs restored", async () => {
    const s = await uiState();
    return urls.every((u) => s.tabs.some((t) => t.url === u)) ? s : null;
  });
  const workspace = s.workspaces.find((w) => w.name === "From Google Chrome");
  if (!workspace) throw new Error(`no imported workspace after the restart: ${JSON.stringify(s.workspaces.map((w) => w.name))}`);
  const tabs = s.tabs.filter((t) => urls.includes(t.url));
  if (tabs.length !== 3 || tabs.some((t) => t.workspace !== workspace.id)) throw new Error(`tabs: ${JSON.stringify(tabs.map((t) => [t.url, t.workspace]))}`);
  if (tabs.some((t) => !t.sleeping)) throw new Error("an imported tab was loaded after the restart");
  if (new Set(tabs.map((t) => t.group)).size !== 2 || tabs.some((t) => t.group === null)) throw new Error("the windows' groups did not come back");

  await command({ cmd: "delete_workspace", id: workspace.id });
  await waitFor("workspace removed", async () => !(await uiState()).workspaces.some((w) => w.id === workspace.id));
});
