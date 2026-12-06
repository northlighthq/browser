// Saved passwords: cards and the login dropdown are drawn on the surface; pages are
// driven with real input over DevTools.
//
// Order: a sequence. "a submitted login offers to save" saves the only login and sets up
// the Passwords keyring; every later check uses them. "a locked keyring is unlocked"
// and "a recovery code" lock and unlock it, as does "a saved password typed or sent on
// another site while the saved passwords are locked"; "a protected container opens"
// locks every keyring and unlocks the Passwords keyring again for the checks after it.
// That check, and "a saved password typed or sent on another site" after it, rely on
// the password check being on, as it is by default. "a login
// saved while locked" adds a second login on the fixture's site, which "with hints on"
// fills from a hint. "a password card in another window" and "a password copied in a
// window that closes" open a second window, use the saved login there and close it.
// shutdown.mjs searches the profile for the passwords after exit.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { userInfo } from "node:os";
import { join } from "node:path";
import { origin, cardOrigin, loginUrl, loginPassword, vaultPassword, loginUser, lockedPassword, lockedUser, sealedToken, sealedPage, sealedPassphrase, siteDataHosts, siteDataMarkers, siteDataExitMarker, siteDataBigMarker, siteDataPassphrase, siteDataReports, internalRequests, connections } from "../lib/fixtures.mjs";
import { sleep, profile, windows, stderr, shownTarget, waitFor, check, ui, surf, uiState, command, atRest, activeTitle, display, child, noticeMatching, dismissNotices } from "../lib/harness.mjs";
import { centerOf, leftClick, click } from "../lib/input.mjs";
import { emptySpace } from "../lib/sidebar.mjs";
import { uiTargets, newWindowUi, stateOf, commandIn, closeWindow } from "./windows.mjs";
import { keyReaches, nativeClickWindow, nativeKeyboard, nativePressAway } from "../lib/keyboard.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

// A file the running browser deletes between listing and reading (Chromium rotates its
// BrowserMetrics files) is gone from the disk, so a search reads it as empty.
const readPresent = (path) => {
  try { return readFileSync(path); } catch (e) { if (e.code === "ENOENT") return Buffer.alloc(0); throw e; }
};

/** The password card or dropdown as drawn on the surface, once shown. */
export const drawnPassword = async () => (await surf.eval(`(() => {
  const c = document.querySelector(".password-layer .password-card.placed:not(.closing)"), place = document.body.dataset.place;
  if (!c || !place || !document.body.classList.contains("shown")) return null;
  return { text: c.innerText, dropdown: c.classList.contains("dropdown") }; })()`)) ?? (await sheetCard());

/**
 * The password card in its sheet in the sidebar (a card that hangs from nothing), as
 * `drawnPassword` describes a card; null when there is none, or it is still rising.
 */
const sheetCard = () => ui.eval(`(() => {
  const c = document.querySelector(".password-sheet:not(.closing)");
  if (!c || c.getAnimations().some((a) => a.playState === "running")) return null;
  return { text: c.innerText, dropdown: false, sheet: true }; })()`);

/**
 * Evaluates `expr` in the document that holds the password card: the sidebar, where
 * `.password-card` is read as its sheet, or else the surface.
 */
export const inCard = async (expr) => (await ui.eval(`!!document.querySelector(".password-sheet:not(.closing)")`))
  ? ui.eval(expr.replaceAll(".password-card", ".password-sheet"))
  : surf.eval(expr);

export const passwordCardGone = () => waitFor("password card closed", async () => {
  const open = (await surf.eval(`document.querySelector(".password-layer .password-card:not(.closing)")?.innerText ?? null`))
    ?? (await ui.eval(`document.querySelector(".password-sheet:not(.closing)")?.innerText ?? null`));
  // The card's text says why it is still open.
  if (open !== null) throw new Error(`still shows: ${JSON.stringify(open)}`);
  return true;
});

/** Clicks the element of the password card matching `selector` whose text includes `label`. */
export const clickInPasswordCard = async (selector, label) => {
  // On the surface, or in its sheet in the sidebar.
  const sheet = (await sheetCard()) !== null;
  const doc = sheet ? ui : surf;
  await atRest(doc);
  const at = await doc.call((card, selector, label) => {
    const e = [...document.querySelectorAll(`${card} ${selector}`)].find((e) => e.textContent.includes(label));
    if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, sheet ? ".password-sheet" : ".password-card", selector, label);
  if (!at) throw new Error(`no "${label}" in the password card`);
  await leftClick(doc, at);
};

/** The centre of the element of the password card matching `selector` whose text includes `label`, in window coordinates. */
export const passwordCardPoint = async (selector, label) => {
  await atRest(surf);
  const at = await surf.call((selector, label) => {
    const e = [...document.querySelectorAll(`.password-card:not(.closing) ${selector}`)].find((e) => e.textContent.includes(label));
    const place = document.body.dataset.place;
    if (!e || !place) return null;
    const [x, y] = JSON.parse(place), r = e.getBoundingClientRect();
    return { x: x + r.x + r.width / 2, y: y + r.y + r.height / 2 };
  }, selector, label);
  if (!at) throw new Error(`no "${label}" in the password card`);
  return at;
};

/**
 * Clicks the element of the password card matching `selector` whose text includes
 * `label`: with the real mouse on the isolated display, else with DevTools input.
 */
const cardClick = async (selector, label) =>
  display && !(await sheetCard()) ? nativeClickWindow(await passwordCardPoint(selector, label)) : clickInPasswordCard(selector, label);

/** The password card's box in window coordinates, once it is at rest. */
export const passwordCardRect = async () => {
  await atRest(surf);
  return surf.eval(`(() => {
    const c = document.querySelector(".password-layer .password-card.placed:not(.closing)"), place = document.body.dataset.place;
    if (!c || !place) return null;
    const [x, y] = JSON.parse(place), r = c.getBoundingClientRect();
    return { left: x + r.left, top: y + r.top, right: x + r.right, bottom: y + r.bottom, width: r.width, height: r.height };
  })()`);
};

/** The token of the password card the browser sent last, while one is open. */
const cardToken = () => ui.eval(`globalThis.passwordCard?.token ?? null`);

/** What the clipboard holds, read as Chromium allows a page to: while it handles a real press. */
export const clipboardText = async () => {
  await ui.eval(`window.__clip = undefined; document.addEventListener("mousedown", () => {
    const take = (e) => { window.__clip = e.clipboardData.getData("text/plain"); e.preventDefault(); };
    document.addEventListener("paste", take, { capture: true, once: true });
    document.execCommand("paste");
  }, { capture: true, once: true }), 1`);
  await click(ui, await emptySpace(), "left");
  return ui.eval("window.__clip ?? null");
};

/** Types `text` into the `index`th field of the password card, as keyboard input. */
export const typeInPasswordCard = async (index, text) => {
  // Once the card is on screen: before, the surface is inert and takes no focus.
  let doc = surf;
  await waitFor(`field ${index} of the password card`, async () => {
    const card = await drawnPassword();
    if (!card) return false;
    doc = card.sheet ? ui : surf;
    return doc.eval(`(() => { const f = document.querySelectorAll("${card.sheet ? ".password-sheet" : ".password-card"} input")[${index}];
      if (!f) return false; f.focus(); return document.activeElement === f; })()`);
  });
  await doc.send("Input.insertText", { text });
};

/** A DevTools session for the shown page or frame whose URL starts with `url`. */
const pageSession = (url) =>
  shownTarget(`page ${url}`, (t) => t.url.startsWith(url) && (t.type === "page" || t.type === "iframe"));

/** Clicks a field of a page and types into it, as a user does. */
export const typeInPage = async (page, selector, text) => {
  await leftClick(page, await centerOf(page, selector));
  await page.send("Input.insertText", { text });
};

export const openLogin = async (url = loginUrl, title = "Login") => {
  await command({ cmd: "navigate", input: url });
  await waitFor(title, async () => (await activeTitle()) === title);
  return pageSession(url);
};

/**
 * Makes a protected container at `protection` whose keyring opens with `passphrase`,
 * through the browser's card; returns it as the UI state lists it (unlocked).
 */
export const newProtectedContainer = async (passphrase, protection = "passwords") => {
  const before = (await uiState()).containers.map((c) => c.id);
  await command({ cmd: "passwords", action: { do: "new_protected_container", protection } });
  await waitFor("method choice", async () => (await drawnPassword())?.text.includes("New protected container"));
  await clickInPasswordCard(".vault-method", "Password");
  await typeInPasswordCard(0, passphrase);
  await typeInPasswordCard(1, passphrase);
  await clickInPasswordCard("button", "Continue");
  await passwordCardGone();
  return waitFor("protected container", async () => (await uiState()).containers.find((c) => !before.includes(c.id) && c.keyring));
};

export const passwordsKeyring = async () => (await uiState()).passwords.keyrings.find((k) => k.passwords);

/** Nothing is drawn for `ms`: no card, no dropdown. */
export const staysQuiet = async (ms, what) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await drawnPassword()) throw new Error(`${what}: ${JSON.stringify(await drawnPassword())}`);
    await sleep(100);
  }
};

export const offerToSave = check("a submitted login offers to save in a sheet in the sidebar, and the first save protects the passwords in the same card", async () => {
  const page = await openLogin();
  try {
    await typeInPage(page, "#user", loginUser);
    await typeInPage(page, "#pass", loginPassword);
    await leftClick(page, await centerOf(page, "#go"));
    const card = await waitFor("save card", async () => {
      const c = await drawnPassword();
      return c?.text.includes("Save password for 127.0.0.1?") ? c : null;
    });
    if (card.text.includes(loginPassword)) throw new Error("the save card shows the password");
    const user = await inCard(`document.querySelector(".password-card .pw-field input")?.value ?? null`);
    if (user !== loginUser) throw new Error(`user name shown: ${user}`);
    // It asks in a sheet in the sidebar, not over the page.
    if (!card.sheet) throw new Error("the save card is not in the sidebar");
    const token = await cardToken();
    await cardClick("button", "Save");
    // No keyring yet: the same card asks for a password to protect them.
    await waitFor("protect step", async () => (await drawnPassword())?.text.includes("Protect your saved passwords"));
    if ((await cardToken()) !== token) throw new Error("the save card was replaced instead of turning into the next step");
    if (!(await drawnPassword()).text.includes("Use a security key or this computer instead")) throw new Error("no other ways offered");
    // Two different passwords: only the second is typed again.
    await typeInPasswordCard(0, vaultPassword);
    await typeInPasswordCard(1, "something else");
    await clickInPasswordCard("button", "Continue");
    await waitFor("mismatch said", async () => (await drawnPassword())?.text.includes("Does not match the first one"));
    const fields = await inCard(`(() => { const f = [...document.querySelectorAll(".password-card input")];
      return [f[0].value.length, f[1].value.length, document.activeElement === f[1]]; })()`);
    if (fields[0] !== vaultPassword.length || fields[1] !== 0 || !fields[2]) throw new Error(`after a mismatch: ${JSON.stringify(fields)}`);
    await typeInPasswordCard(1, vaultPassword);
    await cardClick("button", "Continue");
    // A recovery code is always made with the keyring, and shown once.
    const code = await waitFor("recovery code", () => inCard(`document.querySelector(".password-card .vault-code-text")?.textContent ?? null`));
    if (!(await drawnPassword()).text.includes("Write down your recovery code")) throw new Error(`card: ${(await drawnPassword()).text}`);
    if (JSON.stringify(await uiState()).includes(code)) throw new Error("the code is in the UI state");
    const doneButton = `[...document.querySelectorAll(".password-card button")].find((b) => b.textContent.includes("I wrote it down"))`;
    if (!(await inCard(`${doneButton}.disabled`))) throw new Error("the code could be confirmed before it was copied or read");
    await cardClick("button", "Copy");
    await waitFor("confirmable once copied", async () => !(await inCard(`${doneButton}.disabled`)));
    await cardClick("button", "I wrote it down");
    // The same card confirms the save, then closes by itself.
    await waitFor("saved", async () => { const text = (await drawnPassword())?.text ?? ""; return text.includes("Password saved") && text.includes("127.0.0.1"); });
    if ((await cardToken()) !== token) throw new Error("the confirmation is another card");
    await passwordCardGone();
    const clip = await clipboardText();
    if (clip !== code) throw new Error(`clipboard after copying the code: ${JSON.stringify(clip)}`);
    const keyring = await waitFor("keyring created and unlocked", async () => {
      const k = await passwordsKeyring();
      return k?.unlocked ? k : null;
    });
    if (!keyring.methods.some((m) => m.method === "recovery_code")) throw new Error(`methods: ${JSON.stringify(keyring.methods)}`);
    if (JSON.stringify(await uiState()).includes(loginPassword)) throw new Error("the password reached the UI state");
  } finally {
    page.close();
  }
}, 120000);

export const fillOnSite = check("a saved login is offered on its site and fills both fields only when chosen", async () => {
  const page = await openLogin();
  try {
    // Nothing is filled when the page loads.
    await sleep(500);
    const loaded = await page.eval(`[user.value, pass.value]`);
    if (loaded.join("") !== "") throw new Error(`filled on load: ${loaded}`);
    await leftClick(page, await centerOf(page, "#user"));
    const dropdown = await waitFor("dropdown with the user name", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes("alice") ? c : null;
    });
    // One row per user name, without the site again under each, and a way to the settings.
    if (dropdown.text.includes("127.0.0.1")) throw new Error(`the rows repeat the site: ${dropdown.text}`);
    if (!dropdown.text.includes("Manage passwords…")) throw new Error(`no way to the saved passwords: ${dropdown.text}`);
    await sleep(600);
    const shown = await page.eval(`[user.value, pass.value]`);
    if (shown.join("") !== "") throw new Error(`filled without a choice: ${shown}`);
    // A choice that arrives before the dropdown has been on screen for a moment (a
    // click the page lured there) fills nothing: focus the field again and choose at
    // once, as soon as the browser has sent the dropdown.
    // Away from the field: the dropdown closes.
    await leftClick(page, { x: 5, y: 5 });
    await passwordCardGone();
    const before = await ui.eval(`globalThis.passwordCard?.token ?? -1`);
    await leftClick(page, await centerOf(page, "#pass"));
    const early = await waitFor("dropdown sent", () => ui.eval(`(() => { const c = globalThis.passwordCard;
      return c && c.body && c.body.card === "dropdown" && c.token !== ${before} ? c.token : null; })()`), 5000);
    await command({ cmd: "password_card", token: early, action: { do: "fill", row: 0 } });
    // The rows show that they do not take a choice yet, then light up.
    await waitFor("rows drawn dimmed", () => surf.eval(`!!document.querySelector(".password-card .login-rows.arming")`), 3000);
    await waitFor("rows lit", () => surf.eval(`!!document.querySelector(".password-card .login-rows:not(.arming)")`), 3000);
    await sleep(200);
    const rushed = await page.eval(`[user.value, pass.value]`);
    if (rushed.join("") !== "") throw new Error(`filled by an immediate choice: ${rushed}`);
    await waitFor("dropdown with the user name again", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes("alice");
    });
    await sleep(400);
    // A real click once it has been on screen fills.
    await clickInPasswordCard(".login-row", "alice");
    await waitFor("both fields filled", async () => {
      const [user, pass] = await page.eval(`[user.value, pass.value]`);
      return user === loginUser && pass === loginPassword;
    });
    await passwordCardGone();
  } finally {
    page.close();
  }
});

export const manageFromDropdown = check("Manage passwords in the dropdown opens Passwords & keys in the settings", async () => {
  const page = await openLogin();
  try {
    await leftClick(page, await centerOf(page, "#user"));
    await waitFor("dropdown", async () => (await drawnPassword())?.text.includes("Manage passwords"));
    await cardClick(".login-manage", "Manage passwords");
    await passwordCardGone();
    await waitFor("settings on Passwords & keys", () => ui.eval(`document.querySelector(".settings-row.active")?.dataset.page === "passwords"`));
  } finally {
    page.close();
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const generatedPassword = check("a sign-up form gets a strong generated password", async () => {
  const page = await openLogin(`${origin}/signup.html`, "Sign up");
  try {
    await leftClick(page, await centerOf(page, "#new1"));
    await waitFor("generator row", async () => (await drawnPassword())?.text.includes("Use a strong password"));
    await sleep(400);
    await clickInPasswordCard(".login-row", "Use a strong password");
    const [a, b] = await waitFor("generated password", async () => {
      const values = await page.eval(`[new1.value, new2.value]`);
      return values[0] ? values : null;
    });
    if (a !== b || a.length !== 20) throw new Error(`generated: ${a.length} chars, fields equal: ${a === b}`);
    if (!/[a-z]/.test(a) || !/[A-Z]/.test(a) || !/[0-9]/.test(a) || !/[-_.!@#%+]/.test(a)) throw new Error("missing a character class");
    await passwordCardGone();
  } finally {
    page.close();
  }
});

export const crossOriginFrame = check("a cross-origin frame's login form gets nothing and saves nothing", async () => {
  await command({ cmd: "navigate", input: `${origin}/frame-login.html` });
  await waitFor("framed login", async () => (await activeTitle()) === "Framed login");
  const top = await pageSession(`${origin}/frame-login.html`);
  const frame = await pageSession(`http://localhost:${new URL(origin).port}/login.html`);
  try {
    await waitFor("frame laid out", () => frame.eval(`!!document.querySelector("#user")`));
    const box = await top.eval(`(() => { const r = frame.getBoundingClientRect(); return { x: r.x, y: r.y }; })()`);
    const field = async (sel) => {
      const r = await frame.call((sel) => { const r = document.querySelector(sel).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; }, sel);
      return { x: box.x + r.x, y: box.y + r.y };
    };
    await leftClick(top, await field("#user"));
    await top.send("Input.insertText", { text: "mallory" });
    await staysQuiet(1000, "a dropdown for a cross-origin frame");
    await leftClick(top, await field("#pass"));
    await top.send("Input.insertText", { text: loginPassword });
    await leftClick(top, await field("#go"));
    await staysQuiet(1500, "a save card for a cross-origin frame");
  } finally {
    top.close();
    frame.close();
  }
});

export const privateTabsNoPasswords = check("private tabs never offer to save or fill a password", async () => {
  const before = (await uiState()).active;
  await command({ cmd: "new_private_tab" });
  await waitFor("private tab", async () => (await uiState()).active !== before);
  const privateTab = (await uiState()).active;
  try {
    const page = await openLogin();
    try {
      await leftClick(page, await centerOf(page, "#user"));
      await staysQuiet(1000, "a dropdown in a private tab");
      await page.send("Input.insertText", { text: "private-user" });
      await typeInPage(page, "#pass", "private-only-password");
      await leftClick(page, await centerOf(page, "#go"));
      await waitFor("welcome", async () => (await activeTitle()) === "Welcome");
      await staysQuiet(1500, "a save card in a private tab");
    } finally {
      page.close();
    }
  } finally {
    await command({ cmd: "close_tab", id: privateTab });
  }
});

/** The centre of the dropdown's row whose text includes `label`, in window coordinates. */
const dropdownRowAt = async (label) => {
  await atRest(surf);
  const at = await surf.call((label) => {
    const row = [...document.querySelectorAll(".password-card:not(.closing) .login-row")].find((e) => e.textContent.includes(label));
    const place = document.body.dataset.place;
    if (!row || !place) return null;
    const [x, y] = JSON.parse(place), r = row.getBoundingClientRect();
    return { x: x + r.x + r.width / 2, y: y + r.y + r.height / 2 };
  }, label);
  if (!at) throw new Error(`no "${label}" row in the dropdown`);
  return at;
};

/** Clicks the dropdown's row whose text includes `label` with the real mouse. */
const nativeClickRow = async (label) => nativeClickWindow(await dropdownRowAt(label));

export const dropdownTakesRealClicks = check("the dropdown's rows answer a click of the real mouse", async () => {
  // A real press on the surface takes the system's focus from the page, which DevTools
  // input never does: the page reports that its field lost the focus while the click is
  // still on its way.
  const keyboard = nativeKeyboard();
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  const page = await openLogin();
  try {
    await leftClick(page, await centerOf(page, "#user"));
    await waitFor("unlock row", async () => (await drawnPassword())?.text.includes("Unlock saved passwords"));
    await sleep(400);
    // The row closes the dropdown; the unlock card asks in a sheet in the sidebar.
    await nativeClickRow("Unlock saved passwords");
    const unlockCard = await waitFor("unlock card in the sidebar", async () => {
      const c = await drawnPassword();
      return c?.sheet && c.text.includes("Unlock saved passwords") ? c : null;
    });
    if (!unlockCard.text.includes("to fill 127.0.0.1")) throw new Error(`unlock card: ${unlockCard.text}`);
    if (await surf.eval(`!!document.querySelector(".password-layer .password-card:not(.closing)")`)) throw new Error("the dropdown stayed over the page");
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    // Then the dropdown opens again on the field, with the user names.
    await waitFor("dropdown after unlocking", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes(loginUser);
    });
    await sleep(400);
    await nativeClickRow(loginUser);
    await waitFor("both fields filled", async () => {
      const [user, pass] = await page.eval(`[user.value, pass.value]`);
      return user === loginUser && pass === loginPassword;
    });
    await passwordCardGone();
    // The keys typed next go to the page, as after a click on the page's own field.
    const reached = await keyReaches(keyboard, { page, surface: surf, ui });
    if (reached !== "page") throw new Error(`a key after the fill reached ${reached ?? "nothing"}`);
  } finally {
    page.close();
  }
});

export const keptDropdownCloses = check("a dropdown kept through a press that is not a click closes at the next click in the page", async () => {
  // The press takes the page's focus and keeps the dropdown for a click that never
  // comes; the page then has to say when it is pressed again.
  const page = await openLogin(`${origin}/signup.html`, "Sign up");
  try {
    await leftClick(page, await centerOf(page, "#new1"));
    await waitFor("generator row", async () => (await drawnPassword())?.text.includes("Use a strong password"));
    await sleep(400);
    const row = await dropdownRowAt("Use a strong password");
    await nativePressAway(row, { x: row.x, y: row.y + 200 });
    await sleep(500);
    if (!(await drawnPassword())) throw new Error("the press alone closed the dropdown");
    await leftClick(page, { x: 400, y: 300 });
    await passwordCardGone();
    if (await page.eval("new1.value")) throw new Error("the press filled a password");
  } finally {
    page.close();
  }
});

export const fillFailureShown = check("a chosen login that cannot be filled says why in the window", async () => {
  // A second login, deleted between showing its row and the click: the vault no longer
  // has it, and the dropdown is gone by then.
  if (!(await passwordsKeyring())?.unlocked) throw new Error("needs the Passwords keyring unlocked");
  const other = `bob.${Date.now()}`;
  const page = await openLogin();
  try {
    await typeInPage(page, "#user", `${other}-typo`);
    await typeInPage(page, "#pass", "bob-only-password");
    await leftClick(page, await centerOf(page, "#go"));
    // The user name is shown in its field on the card, and is corrected there.
    await waitFor("save card", async () => (await drawnPassword())?.text.includes("Save password for")
      && (await inCard(`document.querySelector(".password-card .pw-field input")?.value ?? null`)) === `${other}-typo`);
    await waitFor("user name field", () => inCard(`(() => { const f = document.querySelector(".password-card .pw-field input");
      f.focus(); f.select(); return document.activeElement === f; })()`));
    await ((await sheetCard()) ? ui : surf).send("Input.insertText", { text: other });
    await clickInPasswordCard("button", "Save");
    await passwordCardGone();
  } finally {
    page.close();
  }
  await command({ cmd: "passwords", action: { do: "show_logins", open: true } });
  const id = await waitFor("second login listed", async () => (await uiState()).passwords.logins?.find((l) => l.username === other)?.id);
  if ((await uiState()).passwords.logins.some((l) => l.username === `${other}-typo`)) throw new Error("saved with the user name before it was corrected");
  const again = await openLogin();
  try {
    await leftClick(again, await centerOf(again, "#user"));
    await waitFor("dropdown with both logins", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes(loginUser) && c.text.includes(other);
    });
    await command({ cmd: "passwords", action: { do: "delete", id } });
    await waitFor("deleted", async () => !(await uiState()).passwords.logins?.some((l) => l.username === other));
    await sleep(400);
    await clickInPasswordCard(".login-row", other);
    await passwordCardGone();
    const notice = await waitFor("notice", () => noticeMatching("could not be filled"));
    const values = await again.eval(`[user.value, pass.value]`);
    if (values.join("") !== "") throw new Error(`filled: ${values}`);
    await command({ cmd: "dismiss_notice", id: notice.id });
  } finally {
    again.close();
    await command({ cmd: "passwords", action: { do: "show_logins", open: false } });
  }
});

export const unlockFromDropdown = check("a locked keyring is unlocked from the dropdown with its password", async () => {
  // The dropdown's keys are typed on the real keyboard, which reaches the dropdown only
  // through the view that has the focus.
  const keyboard = nativeKeyboard();
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  const page = await openLogin();
  try {
    await leftClick(page, await centerOf(page, "#user"));
    await waitFor("unlock row", async () => (await drawnPassword())?.text.includes("Unlock saved passwords"));
    await sleep(400);
    await clickInPasswordCard(".login-row", "Unlock saved passwords");
    await waitFor("password prompt", () => inCard(`document.querySelectorAll(".password-card input").length === 1`));
    await typeInPasswordCard(0, "not the password");
    await clickInPasswordCard("button", "Unlock");
    await waitFor("wrong password said", async () => (await drawnPassword())?.text.includes("Wrong password. Try again."));
    // The card shakes; what was typed stays, selected, to be typed over.
    const kept = await waitFor("typed text selected", () => inCard(`(() => {
      const f = document.querySelector(".password-card input"), form = document.querySelector(".password-card .vault-form");
      return document.activeElement === f && f.selectionStart === 0 && f.selectionEnd === f.value.length
        ? [f.value.length, form.classList.contains("shake") || form.classList.contains("shake2")] : null; })()`));
    if (kept[0] !== "not the password".length || !kept[1]) throw new Error(`after a wrong password: ${JSON.stringify(kept)}`);
    // After three wrong passwords the next try waits (1 s, then 2 s): the card counts
    // down and holds its Unlock button until then.
    const unlockButton = `[...document.querySelectorAll(".password-card button.primary")].find((b) => b.textContent.includes("Unlock"))`;
    const tryAgain = async () => {
      await waitFor("Unlock usable", async () => !(await inCard(`${unlockButton}?.disabled ?? true`)), 10000);
      await typeInPasswordCard(0, "still not the password");
      await clickInPasswordCard("button.primary", "Unlock");
    };
    await tryAgain();
    await waitFor("second wrong password said", async () => (await drawnPassword())?.text.includes("Wrong password. Try again."));
    await tryAgain();
    await waitFor("a wait counted", async () => (await drawnPassword())?.text.includes("Try again in 1 s.") && (await inCard(`${unlockButton}.disabled`)));
    await tryAgain();
    await waitFor("a longer wait", async () => (await drawnPassword())?.text.includes("Try again in 2 s."), 5000);
    await waitFor("the wait counting down", async () => (await drawnPassword())?.text.includes("Try again in 1 s."), 3000);
    await waitFor("Unlock usable again", async () => !(await inCard(`${unlockButton}.disabled`)), 5000);
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await waitFor("dropdown after unlocking", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes("alice");
    });
    if (!(await passwordsKeyring())?.unlocked) throw new Error("not unlocked");
    // The password was typed into the card in its sheet; once it closes, the keyboard
    // focus is back in the page's field, with nothing pressed in between.
    await waitFor("the page's field focused again", () => page.eval(`document.hasFocus() && document.activeElement?.id === "user"`));
    // The dropdown's keys reach the browser before the page: Down chooses the first
    // row, Escape closes the dropdown.
    keyboard.press("Down");
    await waitFor("row highlighted", () => surf.eval(`!!document.querySelector(".password-card .login-row.highlighted")`));
    keyboard.press("Escape");
    await passwordCardGone();
    const values = await page.eval(`[user.value, pass.value]`);
    if (values.join("") !== "") throw new Error(`filled by keys without Enter: ${values}`);
  } finally {
    page.close();
  }
});

/** Clicks the button of the scam warning sheet whose text is `label`. */
export const clickWarning = async (label) => {
  await atRest(ui);
  const at = await ui.call((label) => {
    const b = [...document.querySelectorAll(".notice.warning button")].find((b) => b.textContent.trim() === label);
    if (!b) return null; const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, label);
  if (!at) throw new Error(`no "${label}" in the warning sheet`);
  await leftClick(ui, at);
};

/** The scam warning drawn in the sidebar, once shown. */
const drawnWarning = () => ui.eval(`document.querySelector(".notice.warning")?.innerText ?? null`);

export const passwordOnAnotherSiteLocked = check("a saved password typed or sent on another site while the saved passwords are locked is warned about as one it may be, and nothing offers to save it", async () => {
  // The same pages as the check after this one, with the keyring locked: the browser
  // compares the saved passwords' tags (ADR 0033 section 7), which name no site, so the
  // warning names only the page. Both warnings are closed with "Close tab": a dismissal
  // would last until the browser closes.
  const keyring = await passwordsKeyring();
  if (!keyring?.unlocked) throw new Error("needs the Passwords keyring unlocked");
  const tags = join(profile, "passwords", `${keyring.id}.tags`);
  if (!existsSync(tags)) throw new Error("no saved-password tags with the password check on");
  for (const text of [loginUser, loginPassword, origin.replace(/^https?:\/\//, "")]) {
    if (readPresent(tags).includes(Buffer.from(text))) throw new Error(`${JSON.stringify(text)} found in the tags file`);
  }
  const foreign = `${cardOrigin}/login.html`;
  const before = (await uiState()).active;
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  const opened = [];
  const openForeign = async () => {
    await command({ cmd: "open_tab", url: foreign });
    await waitFor("foreign login page", async () => (await activeTitle()) === "Login");
    opened.push((await uiState()).active);
    return pageSession(foreign);
  };
  const noSaveOffer = async () => {
    const end = Date.now() + 1500;
    while (Date.now() < end) {
      const card = await drawnPassword();
      if (card?.text.includes("Save password")) throw new Error(`a save offer for a password that may be saved for another site: ${card.text}`);
      await sleep(100);
    }
  };
  const closeWarnedTab = async () => {
    const tabs = (await uiState()).tabs.length;
    await clickWarning("Close tab");
    await waitFor("tab closed", async () => (await uiState()).tabs.length === tabs - 1 && !(await uiState()).warning);
  };
  let page = null;
  try {
    // Sent: filled without keys and submitted.
    page = await openForeign();
    await typeInPage(page, "#user", loginUser);
    await typeInPage(page, "#pass", loginPassword);
    await leftClick(page, await centerOf(page, "#go"));
    const sent = await waitFor("sent warning", async () => (await uiState()).warning);
    if (sent.kind !== "password_sent" || sent.site !== "localhost"
      || sent.text !== "What you sent to localhost may be a password you saved for another site. If so, change it on that site now.") {
      throw new Error(`warning: ${JSON.stringify(sent)}`);
    }
    await waitFor("warning sheet", async () => (await drawnWarning())?.includes("may be a password you saved"));
    await noSaveOffer();
    await closeWarnedTab();
    page.close();
    page = null;

    // Typed: real keys into the password field, then Tab leaves it. Nothing is
    // compared while it is typed.
    const keyboard = nativeKeyboard();
    page = await openForeign();
    await leftClick(page, await centerOf(page, "#pass"));
    keyboard.type(loginPassword);
    await waitFor("typed into the page", async () => (await page.eval("pass.value")) === loginPassword);
    await sleep(1000);
    if ((await uiState()).warning) throw new Error(`warned before the field was left: ${JSON.stringify((await uiState()).warning)}`);
    keyboard.press("Tab");
    const typed = await waitFor("typed warning", async () => (await uiState()).warning);
    if (typed.kind !== "password_typed" || typed.site !== "localhost"
      || typed.text !== "What you typed may be a password you saved for another site. This page is localhost.") {
      throw new Error(`warning: ${JSON.stringify(typed)}`);
    }
    if (await page.eval(`location.pathname !== "/login.html"`)) throw new Error("the form was sent by leaving the field");
    await closeWarnedTab();
    page.close();
    page = null;

    // On the site it is saved for, the same password leaves its field without a
    // warning: the page's site is matched against the tags' site ids.
    await command({ cmd: "open_tab", url: loginUrl });
    await waitFor("own login page", async () => (await activeTitle()) === "Login");
    opened.push((await uiState()).active);
    page = await pageSession(loginUrl);
    await leftClick(page, await centerOf(page, "#pass"));
    keyboard.type(loginPassword);
    await waitFor("typed into its own site", async () => (await page.eval("pass.value")) === loginPassword);
    keyboard.press("Tab");
    // Two derivations (the tag, then the page's site) take well under this.
    await sleep(2500);
    if ((await uiState()).warning) throw new Error(`warned on the password's own site: ${JSON.stringify((await uiState()).warning)}`);
    if ((await passwordsKeyring())?.unlocked) throw new Error("the check unlocked the keyring");
  } finally {
    page?.close();
    for (const id of opened) {
      if ((await uiState()).tabs.some((t) => t.id === id)) await command({ cmd: "close_tab", id });
    }
    if (!(await passwordsKeyring())?.unlocked) await unlockPasswords(keyring.id);
    await command({ cmd: "activate", id: before, focus: true });
  }
});

export const passwordOnAnotherSite = check("a saved password typed or sent on another site is warned about in the sidebar, and nothing offers to save it", async () => {
  // The login is saved for 127.0.0.1; the same form on localhost is another site. The
  // typed case needs the real keyboard: the browser watches the keys the window gets,
  // which DevTools input never passes through.
  if (!(await passwordsKeyring())?.unlocked) throw new Error("needs the Passwords keyring unlocked");
  const foreign = `${cardOrigin}/login.html`;
  // The checks after this one use the tab that was active before it.
  const before = (await uiState()).active;
  const openForeign = async () => {
    await command({ cmd: "open_tab", url: foreign });
    await waitFor("foreign login page", async () => (await activeTitle()) === "Login");
    return pageSession(foreign);
  };
  // Sent: filled without keys and submitted.
  let page = await openForeign();
  try {
    await typeInPage(page, "#user", loginUser);
    await typeInPage(page, "#pass", loginPassword);
    await leftClick(page, await centerOf(page, "#go"));
    const warning = await waitFor("sent warning", async () => (await uiState()).warning);
    if (warning.kind !== "password_sent" || warning.site !== "localhost"
      || warning.text !== "You sent the password you saved for 127.0.0.1 to localhost. If this is not 127.0.0.1, change that password there now.") {
      throw new Error(`warning: ${JSON.stringify(warning)}`);
    }
    await waitFor("warning sheet", async () => (await drawnWarning())?.includes("You sent the password"));
    await staysQuiet(1500, "a save offer for a password saved for another site");
    const tabs = (await uiState()).tabs.length;
    await clickWarning("Close tab");
    await waitFor("tab closed", async () => (await uiState()).tabs.length === tabs - 1 && !(await uiState()).warning);
  } finally {
    page.close();
  }
  // Typed: each key on the real keyboard; the warning comes before any submit.
  const keyboard = nativeKeyboard();
  page = await openForeign();
  try {
    await leftClick(page, await centerOf(page, "#pass"));
    keyboard.type(loginPassword);
    await waitFor("typed into the page", async () => (await page.eval("pass.value")) === loginPassword);
    const warning = await waitFor("typed warning", async () => (await uiState()).warning);
    if (warning.kind !== "password_typed"
      || warning.text !== "You typed the password you saved for 127.0.0.1. This page is localhost, not 127.0.0.1.") {
      throw new Error(`warning: ${JSON.stringify(warning)}`);
    }
    await waitFor("warning sheet", async () => (await drawnWarning())?.includes("localhost"));
    // Dismissed, the pair of sites does not warn again this session.
    await clickWarning("Dismiss");
    await waitFor("dismissed", async () => !(await uiState()).warning && (await drawnWarning()) === null);
    await page.eval(`pass.value = "", pass.focus(), true`);
    keyboard.type(loginPassword);
    await waitFor("typed again", async () => (await page.eval("pass.value")) === loginPassword);
    await sleep(1500);
    if ((await uiState()).warning) throw new Error(`warned again after a dismissal: ${JSON.stringify((await uiState()).warning)}`);
  } finally {
    page.close();
    await command({ cmd: "close_tab", id: null });
    await command({ cmd: "activate", id: before, focus: true });
  }
});

export const dropdownAboveField = check("a dropdown without room below its field opens above it, also again once unlocked from the sidebar", async () => {
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  const page = await openLogin();
  try {
    // The form at the bottom of the page.
    await page.eval(`document.body.style.paddingTop = (innerHeight - 50) + "px", 1`);
    await leftClick(page, await centerOf(page, "#user"));
    await waitFor("unlock row", async () => (await drawnPassword())?.text.includes("Unlock saved passwords"));
    const field = await ui.eval(`globalThis.passwordCard.body.field`);
    const fieldTop = field[1];
    const dropdown = await passwordCardRect();
    if (Math.abs(dropdown.bottom - (fieldTop - 4)) > 1) throw new Error(`dropdown at ${JSON.stringify(dropdown)}, field top ${fieldTop}`);
    if ((await surf.eval(`document.querySelector(".password-card").style.getPropertyValue("--origin")`)) !== "bottom left") throw new Error("the dropdown does not grow from its bottom");
    await sleep(400);
    await nativeClickRow("Unlock saved passwords");
    await waitFor("unlock card in the sidebar", async () => (await drawnPassword())?.sheet);
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await waitFor("dropdown after unlocking", async () => (await drawnPassword())?.text.includes(loginUser));
    const after = await passwordCardRect();
    if (Math.abs(after.bottom - (fieldTop - 4)) > 1) throw new Error(`dropdown after unlocking at ${JSON.stringify(after)}`);
    nativeKeyboard().press("Escape");
    await passwordCardGone();
  } finally {
    page.close();
  }
});

export const recoveryCode = check("a recovery code is shown once and unlocks the keyring", async () => {
  const keyring = await passwordsKeyring();
  await command({ cmd: "passwords", action: { do: "add_method", keyring: keyring.id, method: "recovery_code" } });
  const code = await waitFor("recovery code", () => inCard(`document.querySelector(".password-card .vault-code-text")?.textContent ?? null`));
  if (!/^([0-9A-Z]{4}-){6}[0-9A-Z]{4}$/.test(code)) throw new Error(`code: ${code}`);
  if (JSON.stringify(await uiState()).includes(code)) throw new Error("the code is in the UI state");
  // Once at rest: a sheet in the sidebar shows the code while it still rises.
  await waitFor("recovery code card", async () => (await drawnPassword())?.text.includes("Write down your recovery code"));
  // Without a copy, it can be confirmed after a moment to read it.
  await waitFor("confirmable", () => inCard(`[...document.querySelectorAll(".password-card button")].some((b) => b.textContent.includes("I wrote it down") && !b.disabled)`), 5000);
  await clickInPasswordCard("button", "I wrote it down");
  await passwordCardGone();
  await waitFor("listed", async () => (await passwordsKeyring()).methods.some((m) => m.method === "recovery_code"));
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  await command({ cmd: "passwords", action: { do: "unlock", keyring: keyring.id } });
  await waitFor("password prompt", async () => (await drawnPassword())?.text.includes("Use a recovery code instead"));
  await clickInPasswordCard("button", "Use a recovery code instead");
  await waitFor("code field", () => inCard(`!!document.querySelector(".password-card input.code")`));
  // Typed as people do: lowercase, without some hyphens.
  await typeInPasswordCard(0, code.toLowerCase().replace(/-/g, (m, i) => (i % 2 ? "" : m)));
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  await waitFor("unlocked with the code", async () => (await passwordsKeyring())?.unlocked);
});

/**
 * The files of the browser's own saved-password directories (`passwords`, `vault`) that
 * hold `text`, in UTF-8 or UTF-16. Chromium's own files are left out: the fixture's
 * address is in its caches by design, and the whole profile is searched for the user
 * names and passwords after exit (shutdown.mjs).
 */
const ownFilesWith = (text) => {
  const needles = [Buffer.from(text), Buffer.from(text, "utf16le")];
  const hits = [];
  const walk = (dir) => {
    if (!existsSync(dir)) return;
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readPresent(path).includes(n))) hits.push(path.slice(profile.length + 1));
    }
  };
  walk(join(profile, "passwords"));
  walk(join(profile, "vault"));
  return hits;
};

/** Unlocks the saved passwords from the settings with their password. */
export const unlockPasswords = async (keyring) => {
  await command({ cmd: "passwords", action: { do: "unlock", keyring } });
  await waitFor("password prompt", () => inCard(`document.querySelectorAll(".password-card input").length === 1`));
  await typeInPasswordCard(0, vaultPassword);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  await waitFor("unlocked", async () => (await passwordsKeyring())?.unlocked);
};

export const savedWhileLocked = check("a login saved while locked is sealed until the next unlock, then added and offered for review", async () => {
  const keyring = await passwordsKeyring();
  if (!keyring?.lockedSaves) throw new Error(`saving while locked is not available: ${JSON.stringify(keyring)}`);
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  const queue = join(profile, "passwords", `${keyring.id}.queue`);
  const page = await openLogin();
  try {
    await typeInPage(page, "#user", lockedUser);
    await typeInPage(page, "#pass", lockedPassword);
    await leftClick(page, await centerOf(page, "#go"));
    // The card says the login waits for an unlock, and saving asks for none.
    const card = await waitFor("save card while locked", async () => {
      const c = await drawnPassword();
      return c?.text.includes("Save password for 127.0.0.1?") ? c : null;
    });
    if (!card.text.includes("can be filled after you unlock them")) throw new Error(`save card: ${card.text}`);
    const token = await cardToken();
    await cardClick("button", "Save");
    await waitFor("kept until the unlock", async () => (await drawnPassword())?.text.includes("Encrypted until you unlock saved passwords"));
    if ((await cardToken()) !== token) throw new Error("the confirmation is another card");
    if (await inCard(`document.querySelectorAll(".password-card input").length`)) throw new Error("saving while locked asked for something");
    await passwordCardGone();
    if ((await passwordsKeyring())?.unlocked) throw new Error("saving unlocked the keyring");
  } finally {
    page.close();
  }
  const items = readdirSync(queue).filter((f) => f.endsWith(".item"));
  if (items.length !== 1) throw new Error(`queue: ${readdirSync(queue)}`);
  // Nothing of the login is readable in the browser's files while it waits.
  for (const text of [lockedUser, lockedPassword, origin.replace(/^https?:\/\//, "")]) {
    const hits = ownFilesWith(text);
    if (hits.length) throw new Error(`${JSON.stringify(text)} found in ${hits.join(", ")}`);
  }

  await unlockPasswords(keyring.id);
  // A notice that does not block anything, with the way to the review.
  const notice = await waitFor("notice", () => ui.eval(`document.querySelector(".notice.locked-saves")?.innerText ?? null`));
  if (!notice.includes("1 login saved while locked was added.")) throw new Error(`notice: ${notice}`);
  if (readdirSync(queue).some((f) => f.endsWith(".item"))) throw new Error(`still queued: ${readdirSync(queue)}`);
  await leftClick(ui, await centerOf(ui, ".notice.locked-saves .button.primary"));
  await waitFor("notice gone", async () => (await uiState()).lockedSaves === null);
  await waitFor("settings on Passwords & keys", () => ui.eval(`document.querySelector(".settings-row.active")?.dataset.page === "passwords"`));
  const row = await waitFor("listed for review", () => ui.eval(`(() => {
    const row = [...document.querySelectorAll(".review-list .review-item")].find((r) => r.textContent.includes(${JSON.stringify(lockedUser)}));
    return row ? row.innerText : null; })()`));
  if (!row.includes("Added") || !row.includes("127.0.0.1")) throw new Error(`review row: ${row}`);
  // It is a saved login now, and nothing else changed.
  await waitFor("in the saved logins", async () => (await uiState()).passwords.logins?.some((l) => l.username === lockedUser));
  if (!(await uiState()).passwords.logins.some((l) => l.username === loginUser)) throw new Error("the earlier login is gone");
  await leftClick(ui, await centerOf(ui, ".review-list .keyring-actions .button"));
  await waitFor("review list emptied", async () => (await uiState()).passwords.review.length === 0);
  await command({ cmd: "set_settings_open", open: false });
}, 120000);

export const hintsWhileLocked = check("with hints on, a locked dropdown shows masked user names; one unlocks and fills that login", async () => {
  const keyring = await passwordsKeyring();
  const hints = join(profile, "passwords", `${keyring.id}.hints`);
  // Off by default: no hint file.
  if (keyring.options?.hints !== false) throw new Error(`options: ${JSON.stringify(keyring.options)}`);
  if (existsSync(hints)) throw new Error(`hint files with hints off: ${readdirSync(hints)}`);
  await command({ cmd: "passwords", action: { do: "set_options", save_while_locked: true, hints: true } });
  await waitFor("option shown on", async () => (await passwordsKeyring())?.options?.hints === true);
  // Written on their own thread, one per site: both logins are on the fixture's site.
  await waitFor("hints written", () => existsSync(join(hints, "salt")) && readdirSync(hints).some((f) => f.endsWith(".hint")), 10000);
  for (const text of [loginUser, lockedUser, lockedUser.split("@")[1], origin.replace(/^https?:\/\//, "")]) {
    const hits = ownFilesWith(text);
    if (hits.length) throw new Error(`${JSON.stringify(text)} found in ${hits.join(", ")}`);
  }
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
  const page = await openLogin();
  try {
    await leftClick(page, await centerOf(page, "#user"));
    const dropdown = await waitFor("hint rows", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes("ali•") ? c : null;
    });
    const domain = lockedUser.split("@")[1];
    if (!dropdown.text.includes(`•@${domain}`) || !dropdown.text.includes(lockedUser.slice(0, 3))) throw new Error(`rows: ${dropdown.text}`);
    if (dropdown.text.includes(loginUser) || dropdown.text.includes(lockedUser.split("@")[0])) throw new Error(`a full user name is shown: ${dropdown.text}`);
    if (!dropdown.text.includes("Unlock saved passwords")) throw new Error(`no unlock row: ${dropdown.text}`);
    await waitFor("rows lit", () => surf.eval(`!!document.querySelector(".password-card .login-rows:not(.arming)")`), 3000);
    await clickInPasswordCard(".login-row", "ali•");
    // The unlock card asks in the sidebar; read once its sheet is at rest.
    const unlockCard = await waitFor("unlock card in the sidebar", async () => {
      const c = await drawnPassword();
      return c?.sheet && (await inCard(`document.querySelectorAll(".password-card input").length === 1`)) ? c : null;
    });
    if (!unlockCard.text.includes("to fill 127.0.0.1")) throw new Error(`unlock card: ${unlockCard.text}`);
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    // That login, not the other one of the site.
    await waitFor("both fields filled", async () => {
      const [user, pass] = await page.eval(`[user.value, pass.value]`);
      return user === loginUser && pass === loginPassword;
    });
    await passwordCardGone();
  } finally {
    page.close();
  }
  // Off again: every hint file goes, salt included.
  await command({ cmd: "passwords", action: { do: "set_options", save_while_locked: true, hints: false } });
  await waitFor("hint files deleted", () => !existsSync(hints), 10000);
}, 120000);

export const tpmAccess = check("picking the TPM without access explains it, and Grant access asks the system", async () => {
  // Simulated (`--simulate-missing-tpm-access`): the user is not in group tss, and
  // pkexec is replaced by a fake that logs the command it would have run.
  if (windows) return;
  const user = userInfo().username;
  const keyring = await passwordsKeyring();
  await command({ cmd: "passwords", action: { do: "add_method", keyring: keyring.id, method: "tpm" } });
  const text = await waitFor("access card", async () => {
    const c = await drawnPassword();
    return c?.text.includes("Grant access") ? c.text : null;
  });
  if (!text.includes("/dev/tpmrm0") || !text.includes("tss")) throw new Error(`card: ${text}`);
  // The browser never asks for the system's password itself.
  if (await inCard(`document.querySelectorAll(".password-card input").length`)) throw new Error("the access card has a text field");
  if (!text.includes("Use a terminal instead")) throw new Error(`no other way offered: ${text}`);
  const step = await ui.eval(`globalThis.passwordCard?.body?.step`);
  const command_ = `sudo gpasswd -a ${user} tss`;
  // The simulated system has a running polkit agent (the first way) and a terminal.
  if (step?.step !== "access" || step.state !== "missing" || !step.can_grant || step.command !== command_ || step.way !== "polkit" || !step.terminal || step.next !== "terminal") {
    throw new Error(`step: ${JSON.stringify(step)}`);
  }
  await clickInPasswordCard("button", "Show the command");
  const shown = await waitFor("command", () => inCard(`document.querySelector(".password-card .vault-command code")?.textContent ?? null`));
  if (shown !== command_) throw new Error(`command shown: ${shown}`);
  if (!(await drawnPassword())?.text.includes("Open a terminal that runs it")) throw new Error("no terminal offered next to the command");
  await clickInPasswordCard(".vault-command button", "");
  const logged = stderr.length;
  await clickInPasswordCard("button", "Grant access");
  await waitFor("granted", async () => (await drawnPassword())?.text.includes("You are in the tss group now"));
  const ran = stderr.slice(logged).split("\n").filter((l) => l.includes("TPM access (simulated): would run "));
  const expected = `/usr/bin/pkexec --disable-internal-agent /usr/bin/gpasswd -a ${user} tss`;
  if (ran.length !== 1 || !ran[0].endsWith(`would run ${expected}`)) throw new Error(`fake executor calls: ${JSON.stringify(ran)}`);
  await clickInPasswordCard("button", "Done");
  await passwordCardGone();
  // The copy button put the command on the clipboard, read as Chromium allows a page
  // to: while it handles a real press (on empty sidebar space, which a single left click
  // leaves alone).
  const pasted = async () => {
    await ui.eval(`window.__clip = undefined; document.addEventListener("mousedown", () => {
      const take = (e) => { window.__clip = e.clipboardData.getData("text/plain"); e.preventDefault(); };
      document.addEventListener("paste", take, { capture: true, once: true });
      document.execCommand("paste");
    }, { capture: true, once: true }), 1`);
    await click(ui, await emptySpace(), "left");
    return ui.eval("window.__clip ?? null");
  };
  const clip = await pasted();
  if (clip !== command_) throw new Error(`clipboard after copying the command: ${JSON.stringify(clip)}`);
  // Now listed in the group but not in this session: a new login, never another grant.
  await command({ cmd: "passwords", action: { do: "add_method", keyring: keyring.id, method: "tpm" } });
  const again = await waitFor("relogin", async () => {
    const c = await drawnPassword();
    return c?.text.includes("Log out and back in") ? c.text : null;
  });
  if (again.includes("Grant access")) throw new Error(`asked again: ${again}`);
  await clickInPasswordCard("button", "Close");
  await passwordCardGone();
  if (stderr.slice(logged).split("would run ").length !== 2) throw new Error("the fake executor ran again");
});

export const protectedContainerOpens = check("a protected container opens once its keyring is unlocked", async () => {
  const startTab = (await uiState()).active;
  const before = (await uiState()).containers.map((c) => c.id);
  await command({ cmd: "passwords", action: { do: "new_protected_container" } });
  await waitFor("method choice", async () => (await drawnPassword())?.text.includes("New protected container"));
  await clickInPasswordCard(".vault-method", "Password");
  await typeInPasswordCard(0, "container-only-passphrase");
  await typeInPasswordCard(1, "container-only-passphrase");
  await clickInPasswordCard("button", "Continue");
  await passwordCardGone();
  const added = await waitFor("protected container", async () => (await uiState()).containers.find((c) => !before.includes(c.id) && c.keyring));
  const keyrings = (await uiState()).passwords.keyrings;
  if (!keyrings.some((k) => k.id === added.keyring && !k.passwords)) throw new Error("its keyring is not listed");
  await command({ cmd: "passwords", action: { do: "lock" } });
  await waitFor("locked", async () => (await uiState()).passwords.keyrings.every((k) => !k.unlocked));
  const tabs = (await uiState()).tabs.length;
  await command({ cmd: "new_container_tab", container: added.id });
  await waitFor("unlock prompt", async () => (await drawnPassword())?.text.includes(added.name));
  if ((await uiState()).tabs.length !== tabs) throw new Error("a tab opened before the keyring was unlocked");
  if (existsSync(join(profile, `container-${added.id}`))) throw new Error("the locked container got a directory");
  // The Passwords keyring's password does not open it.
  await typeInPasswordCard(0, vaultPassword);
  await clickInPasswordCard("button", "Unlock");
  await waitFor("refused", async () => (await drawnPassword())?.text.includes("Wrong password"));
  await typeInPasswordCard(0, "container-only-passphrase");
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  await waitFor("container tab", async () => {
    const s = await uiState();
    return s.tabs.some((t) => t.session.kind === "container" && t.session.id === added.id);
  });
  const tab = (await uiState()).tabs.find((t) => t.session.kind === "container" && t.session.id === added.id);
  await command({ cmd: "close_tab", id: tab.id });
  await command({ cmd: "delete_container", id: added.id });
  // Closing the active tab shows its right-hand neighbour, which can be a tab of another
  // container (from the session checks): the tab shown before comes back, as the checks
  // after this one save and fill logins in the default session.
  await command({ cmd: "activate", id: startTab, focus: true });
  await waitFor("the tab shown before", async () => (await uiState()).active === startTab);
  // The checks after this one use the Passwords keyring.
  await command({ cmd: "passwords", action: { do: "unlock", keyring: (await passwordsKeyring()).id } });
  await waitFor("password prompt", async () => (await drawnPassword())?.text.includes("Use a recovery code instead"));
  await typeInPasswordCard(0, vaultPassword);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
});

export const revealAndCopy = check("revealing and copying a saved password ask again, and a copied one leaves the clipboard after 30 s", async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await openSettingsPage("passwords");
  const logins = await waitFor("logins listed", async () => {
    const list = (await uiState()).passwords.logins;
    return list?.length ? list : null;
  });
  const alice = logins.find((l) => l.username === loginUser);
  const confirm = async () => {
    await waitFor("confirmation asked", async () => (await drawnPassword())?.text.includes("Confirm it is you"));
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
  };
  await command({ cmd: "passwords", action: { do: "reveal", id: alice.id } });
  await confirm();
  await waitFor("revealed", async () => (await ui.eval(`document.querySelector(".login-revealed")?.textContent ?? null`)) === loginPassword);
  // The clipboard is read as Chromium allows a page to: while it handles a real press.
  const clipboard = async () => {
    await ui.eval(`window.__clip = undefined; document.addEventListener("mousedown", () => {
      const take = (e) => { window.__clip = e.clipboardData.getData("text/plain"); e.preventDefault(); };
      document.addEventListener("paste", take, { capture: true, once: true });
      document.execCommand("paste");
    }, { capture: true, once: true }), 1`);
    await leftClick(ui, await centerOf(ui, ".login-search"));
    return ui.eval("window.__clip ?? null");
  };
  await command({ cmd: "passwords", action: { do: "copy", id: alice.id } });
  await confirm();
  await waitFor("copied", async () => (await clipboard()) === loginPassword);
  // What the browser reports is said at the top of the section.
  await waitFor("said in the section", () => ui.eval(`document.querySelector(".passwords-message")?.textContent.includes("Password copied") ?? false`));
  await sleep(31000);
  const after = await clipboard();
  if (after === loginPassword) throw new Error("the password is still on the clipboard after 30 s");
  const hidden = await ui.eval(`document.querySelector(".login-revealed")?.textContent ?? null`);
  if (hidden !== null) throw new Error("the revealed password is still shown");
  await command({ cmd: "set_settings_open", open: false });
}, 90000);

/** Opens a second window and shows its settings at "Passwords & keys", with the saved logins listed. */
const secondWindowAtPasswords = async () => {
  const before = await uiTargets();
  await command({ cmd: "new_window" });
  const second = await newWindowUi(before);
  await commandIn(second.session, { cmd: "set_settings_open", open: true });
  await waitFor("its settings shown", () => second.session.eval("!!document.querySelector('.settings')"));
  await openSettingsPage("passwords", second.session);
  const logins = await waitFor("logins listed there", async () => {
    const list = (await stateOf(second.session)).passwords.logins;
    return list?.length ? list : null;
  });
  return { second, alice: logins.find((l) => l.username === loginUser) };
};

/** The password card in the sheet of the window whose UI page is `session`: its text and token. */
const sheetIn = (session) => session.eval(`(() => {
  const c = document.querySelector(".password-sheet:not(.closing)");
  return c && { text: c.innerText, token: globalThis.passwordCard?.token ?? null }; })()`);

/** Waits for the vault card asking to confirm in window `session` and answers it from that window's page. */
const confirmIn = async (session) => {
  const card = await waitFor("confirmation asked there", async () => {
    const c = await sheetIn(session);
    return c?.text.includes("Confirm it is you") && c.token !== null && c;
  });
  const answer = await commandIn(session, { cmd: "password_card", token: card.token, action: { do: "secret", text: vaultPassword } });
  if (typeof answer === "string" && answer.startsWith("ERR")) throw new Error(`the card refused the password: ${answer}`);
};

export const cardsStayInTheirWindow = check("a password card in another window takes actions only from there, and a password it reveals shows there", async () => {
  const { second, alice } = await secondWindowAtPasswords();
  try {
    await commandIn(second.session, { cmd: "passwords", action: { do: "reveal", id: alice.id } });
    const card = await waitFor("confirmation asked there", async () => {
      const c = await sheetIn(second.session);
      return c?.text.includes("Confirm it is you") && c.token !== null && c;
    });
    // Tokens are shared by every window: the first window's page sending this one acts
    // on nothing.
    const logged = stderr.length;
    await command({ cmd: "password_card", token: card.token, action: { do: "cancel" } });
    await waitFor("the refusal logged", () => stderr.slice(logged).includes("error: that card is no longer open"));
    if (!(await sheetIn(second.session))) throw new Error("the first window's page canceled the second window's card");
    // The first window has the focus when the vault answers: the password still goes
    // to the window that asked for it.
    await command({ cmd: "focus_address_bar" });
    await waitFor("the first window focused", () => ui.eval("document.hasFocus()"));
    await confirmIn(second.session);
    await waitFor("revealed in the second window", async () =>
      (await second.session.eval(`document.querySelector(".login-revealed")?.textContent ?? null`)) === loginPassword);
    if ((await ui.eval(`document.querySelector(".login-revealed")?.textContent ?? null`)) !== null) throw new Error("the first window shows the password too");
  } finally {
    await closeWindow(second);
  }
});

export const clipboardClearedAfterItsWindow = check("a password copied in a window that closes still leaves the clipboard after 30 s", async () => {
  const { second, alice } = await secondWindowAtPasswords();
  let copied;
  try {
    await commandIn(second.session, { cmd: "passwords", action: { do: "copy", id: alice.id } });
    await confirmIn(second.session);
    copied = Date.now();
    await waitFor("copied", async () => (await clipboardText()) === loginPassword);
  } finally {
    await closeWindow(second);
  }
  await sleep(Math.max(0, copied + 31000 - Date.now()));
  const after = await clipboardText();
  if (after === loginPassword) throw new Error("the password is still on the clipboard 30 s after its window closed");
}, 90000);

export const settingsCardsInTheirColumn = check("a card from Passwords & keys rises as a sheet in the settings' column, not over the page", async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await openSettingsPage("passwords");
  await waitFor("keyring shown", () => ui.eval(`!!document.querySelector(".passwords-keyring")`));
  try {
    if (!(await ui.eval(`!!document.querySelector(".ways-toggle.open")`))) await leftClick(ui, await centerOf(ui, ".ways-toggle"));
    await waitFor("ways to unlock", () => ui.eval(`!!document.querySelector(".passwords-keyring .method-row")`));
    const at = await ui.call(() => {
      const b = [...document.querySelectorAll(".passwords-keyring .method-row button")].find((b) => b.textContent.includes("Change"));
      b.scrollIntoView({ block: "nearest" });
      const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
    });
    await leftClick(ui, at);
    await waitFor("change card", async () => (await drawnPassword())?.text.includes("Change the password"));
    const placed = await ui.eval(`(() => {
      const sheet = document.querySelector(".settings-nav > .password-sheet");
      const nav = document.querySelector(".settings-nav");
      if (!sheet || !nav) return null;
      const s = sheet.getBoundingClientRect(), n = nav.getBoundingClientRect();
      return { inside: s.left >= n.left - 1 && s.right <= n.right + 1 && Math.abs(s.bottom - n.bottom) <= 2, sheet: [s.left, s.right, s.bottom], nav: [n.left, n.right, n.bottom] };
    })()`);
    if (!placed?.inside) throw new Error(`sheet not in the settings' column: ${JSON.stringify(placed)}`);
    if (await surf.eval(`!!document.querySelector(".password-layer .password-card")`)) throw new Error("a card is also drawn on the surface");
  } finally {
    if (await drawnPassword()) {
      await clickInPasswordCard("button", "Cancel");
      await passwordCardGone();
    }
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const listedNotExported = check("saved logins are listed in the settings and never exported", async () => {
  await command({ cmd: "passwords", action: { do: "show_logins", open: true } });
  const logins = await waitFor("logins listed", async () => {
    const list = (await uiState()).passwords.logins;
    return list?.length ? list : null;
  });
  if (!logins.some((l) => l.site === "127.0.0.1" && l.username === loginUser)) throw new Error(JSON.stringify(logins));
  if (JSON.stringify(logins).includes(loginPassword)) throw new Error("the list carries a password");
  const refused = await command({ cmd: "passwords", action: { do: "export" } });
  if (!String(refused).startsWith("ERR")) throw new Error("an export command was accepted");
  await command({ cmd: "passwords", action: { do: "show_logins", open: false } });
});

// Sealed containers: a protected container at level "cookies" keeps its cookies and tabs
// sealed under its keyring. "...keeps its cookies and tabs sealed" leaves the container
// unlocked with a tab open, so they are sealed as the browser exits; shutdown.mjs then
// searches the profile for the cookie value and the address. "...come back after a
// restart" runs after shutdown.restart.
let sealedBox;

const echoTitle = (part) => waitFor(`echo ${part}`, async () => {
  const title = (await uiState()).tabs.find((t) => t.url.includes(part))?.title;
  return title?.startsWith("echo ") && title;
});

const activeSession = async () => {
  const s = await uiState();
  return s.tabs.find((t) => t.id === s.active)?.session;
};

export const sealedContainerCookies = check("a protected container at level \"cookies\" keeps its cookies and tabs sealed", async () => {
  const before = (await uiState()).containers.map((c) => c.id);
  await command({ cmd: "passwords", action: { do: "new_protected_container", protection: "cookies" } });
  await waitFor("method choice", async () => (await drawnPassword())?.text.includes("New protected container"));
  await clickInPasswordCard(".vault-method", "Password");
  await typeInPasswordCard(0, sealedPassphrase);
  await typeInPasswordCard(1, sealedPassphrase);
  await clickInPasswordCard("button", "Continue");
  await passwordCardGone();
  sealedBox = await waitFor("protected container", async () => (await uiState()).containers.find((c) => !before.includes(c.id) && c.keyring));
  if (sealedBox.protection !== "cookies") throw new Error(`level ${sealedBox.protection}`);
  await command({ cmd: "new_container_tab", container: sealedBox.id });
  await waitFor("container tab", async () => (await activeSession())?.id === sealedBox.id);
  await command({ cmd: "navigate", input: `${origin}/set-cookie?box=${sealedToken};Max-Age=86400` });
  await waitFor("lasting cookie", async () => (await activeTitle())?.startsWith(`set box=${sealedToken}`));
  await command({ cmd: "navigate", input: `${origin}/set-cookie?boxsession=1` });
  await waitFor("session cookie", async () => (await activeTitle()) === "set boxsession=1");
  await command({ cmd: "navigate", input: `${origin}/echo?${sealedPage}` });
  const seen = await echoTitle(sealedPage);
  if (!seen.includes(`box=${sealedToken}`)) throw new Error(`the container sees ${seen}`);
  // Its context is memory-only: no profile directory of its own.
  if (existsSync(join(profile, `container-${sealedBox.id}`))) throw new Error("the protected container got a profile directory");
});

export const sealedContainerAfterRestart = check("a protected container's cookies and tabs come back after a restart and an unlock", async () => {
  if (!sealedBox) throw new Error("needs the container from the check before the restart");
  const box = (await uiState()).containers.find((c) => c.id === sealedBox.id);
  if (!box) throw new Error("the container was not kept");
  if ((await uiState()).restoreOffer) throw new Error("tabs were offered before the container was unlocked");
  await command({ cmd: "new_container_tab", container: box.id });
  await waitFor("unlock prompt", async () => (await drawnPassword())?.text.includes(box.name));
  await typeInPasswordCard(0, sealedPassphrase);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  const offer = await waitFor("tabs offered", async () => (await uiState()).restoreOffer);
  if (offer.container !== box.id || offer.tabs < 1) throw new Error(`offer ${JSON.stringify(offer)}`);
  await command({ cmd: "restore_container_tabs", container: box.id, restore: true });
  // The page it had open is back, in the container.
  await waitFor("the tab back", async () => (await uiState()).tabs.some((t) => t.url.includes(sealedPage) && t.session.id === box.id));
  // Its cookies, the lasting one and the session one, are sent again.
  await command({ cmd: "new_container_tab", container: box.id });
  await waitFor("container tab", async () => (await activeSession())?.id === box.id);
  await command({ cmd: "navigate", input: `${origin}/echo?afterrestart` });
  const seen = await echoTitle("afterrestart");
  if (!seen.includes(`box=${sealedToken}`) || !seen.includes("boxsession=1")) throw new Error(`after a restart the container sees "${seen}"`);
});

export const lockingClosesSealedTabs = check("locking a protected container saves and closes its tabs, and leaves nothing to find until it is unlocked", async () => {
  if (!sealedBox) throw new Error("needs the container from the checks before");
  const inBox = async () => (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === sealedBox.id);
  const open = (await inBox()).length;
  if (open < 2) throw new Error(`expected the container's tabs from the check before, found ${open}`);
  await command({ cmd: "passwords", action: { do: "lock_keyring", keyring: sealedBox.keyring } });
  await waitFor("its tabs closed and its keyring locked", async () => {
    const s = await uiState();
    return !(await inBox()).length && s.passwords.keyrings.some((k) => k.id === sealedBox.keyring && !k.unlocked);
  });
  if (!(await uiState()).tabs.length) throw new Error("locking left no tab open");
  // Nothing in the browser tells what it had open.
  await command({ cmd: "reopen_closed_tab" });
  await sleep(500);
  if ((await uiState()).tabs.some((t) => t.url.includes(sealedPage) || t.url.includes("afterrestart"))) throw new Error("a locked container's tab was reopened");
  await command({ cmd: "suggest", input: sealedPage });
  await sleep(300);
  if ((await uiState()).suggestions.length) throw new Error("a locked container's page is suggested");
  await command({ cmd: "suggest", input: "" });
  // Nor anything on disk.
  const needles = [sealedToken, sealedPage].flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readPresent(path).includes(n))) hits.push(path.slice(profile.length + 1));
    }
  };
  walk(profile);
  if (hits.length) throw new Error(`found in ${hits.join(", ")} while locked`);
  // Unlocking from the settings offers the tabs again, and they come back.
  await command({ cmd: "passwords", action: { do: "unlock", keyring: sealedBox.keyring } });
  await typeInPasswordCard(0, sealedPassphrase);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  const offer = await waitFor("tabs offered", async () => (await uiState()).restoreOffer);
  if (offer.container !== sealedBox.id || offer.tabs !== open) throw new Error(`offer ${JSON.stringify(offer)} for ${open} tabs`);
  await command({ cmd: "restore_container_tabs", container: sealedBox.id, restore: true });
  await waitFor("the tabs back", async () => (await inBox()).length === open);
});

// Sealed site data: a protected container at level "everything" also keeps its sites'
// local storage, IndexedDB, Cache Storage and private files sealed. "...seals its sites'
// storage" writes all four on two loopback origins, locks, searches the profile, and
// unlocks; every page that runs afterwards reports what it found, so a page that loaded
// before its site data was back fails it. "...at exit" changes one origin and leaves the
// container open, so the exit seals it; "...after a restart" reads it back.
let siteBox;

const siteOrigins = () => siteDataHosts.map((h) => `http://${h}:${new URL(origin).port}`);

/** Every file of the profile holding a marker of the site-data checks, ASCII or UTF-16. */
const siteDataHits = () => {
  const needles = [...siteDataMarkers, siteDataExitMarker, siteDataBigMarker, ...siteDataHosts].flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readPresent(path).includes(n))) hits.push(path.slice(profile.length + 1));
    }
  };
  walk(profile);
  return hits;
};

/** Waits for a report from `origin` after the first `from` reports, and returns it. */
const reportFrom = (from, siteOrigin) =>
  waitFor(`a report from ${siteOrigin}`, async () => siteDataReports.slice(from).find((r) => r.origin === siteOrigin), 20000);

/** Unlocks the site-data container from the settings and brings its tabs back at once. */
const unlockSiteBox = async () => {
  await command({ cmd: "passwords", action: { do: "unlock", keyring: siteBox.keyring } });
  await typeInPasswordCard(0, siteDataPassphrase);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  // The offer comes before the site data is back; taking it at once is the race a gate
  // must win.
  const offer = await waitFor("tabs offered", async () => (await uiState()).restoreOffer);
  if (offer.container !== siteBox.id) throw new Error(`offer ${JSON.stringify(offer)}`);
  await command({ cmd: "restore_container_tabs", container: siteBox.id, restore: true });
};

export const everythingSealsSiteData = check("a protected container at level \"everything\" seals its sites' storage at a lock and puts it back before its pages load", async () => {
  const [a, b] = siteOrigins();
  const before = (await uiState()).containers.map((c) => c.id);
  await command({ cmd: "passwords", action: { do: "new_protected_container", protection: "everything" } });
  await waitFor("method choice", async () => (await drawnPassword())?.text.includes("New protected container"));
  await clickInPasswordCard(".vault-method", "Password");
  await typeInPasswordCard(0, siteDataPassphrase);
  await typeInPasswordCard(1, siteDataPassphrase);
  await clickInPasswordCard("button", "Continue");
  await passwordCardGone();
  siteBox = await waitFor("protected container", async () => (await uiState()).containers.find((c) => !before.includes(c.id) && c.keyring));
  if (siteBox.protection !== "everything") throw new Error(`level ${siteBox.protection}`);
  await command({ cmd: "new_container_tab", container: siteBox.id });
  await waitFor("container tab", async () => (await activeSession())?.id === siteBox.id);
  for (const [i, site] of [a, b].entries()) {
    await command({ cmd: "navigate", input: `${site}/sitedata.html?write=${siteDataMarkers[i]}` });
    await waitFor(`written on ${site}`, async () => (await activeTitle()) === `written ${siteDataMarkers[i]}`);
  }
  // The tab left open reads origin b, so the tab brought back reads it again at unlock.
  await command({ cmd: "navigate", input: `${b}/sitedata.html` });
  const all = (m) => [m, m, m, m].join(",");
  await waitFor("read before locking", async () => (await activeTitle()) === `read ${all(siteDataMarkers[1])}`);
  if (existsSync(join(profile, `container-${siteBox.id}`))) throw new Error("the protected container got a profile directory");

  const connectionsBefore = connections.length;
  await command({ cmd: "passwords", action: { do: "lock_keyring", keyring: siteBox.keyring } });
  const inBox = async () => (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === siteBox.id);
  await waitFor("its tabs closed and its keyring locked", async () => {
    const s = await uiState();
    return !(await inBox()).length && s.passwords.keyrings.some((k) => k.id === siteBox.keyring && !k.unlocked);
  }, 15000);
  const notice = await noticeMatching("site data");
  if (notice) throw new Error(`the lock says: ${notice.text}`);
  // The internal documents never left the browser, and nothing connected ahead.
  if (internalRequests.length) throw new Error(`the server was asked for ${internalRequests.join(", ")}`);
  const idle = connections.slice(connectionsBefore).filter((c) => c.requests === 0);
  if (idle.length) throw new Error(`${idle.length} connections opened while locking carried no request`);
  // Nothing of the sites on disk while locked, and the sealed file is there.
  const hits = siteDataHits();
  if (hits.length) throw new Error(`found in ${hits.join(", ")} while locked`);
  const sealedFile = join(profile, "sealed", `${siteBox.keyring}.container-${siteBox.id}.sitedata`);
  if (!existsSync(sealedFile)) throw new Error("no sealed site data was written, so the search proves nothing");

  const from = siteDataReports.length;
  await unlockSiteBox();
  const fromB = await reportFrom(from, b);
  await command({ cmd: "new_container_tab", container: siteBox.id });
  await waitFor("container tab", async () => (await activeSession())?.id === siteBox.id);
  await command({ cmd: "navigate", input: `${a}/sitedata.html` });
  const fromA = await reportFrom(from, a);
  // Every page that ran after the unlock found all four storage types as written.
  for (const r of siteDataReports.slice(from)) {
    const marker = r.origin === a ? siteDataMarkers[0] : siteDataMarkers[1];
    if (r.found !== all(marker)) throw new Error(`a page of ${r.origin} found "${r.found}" (local storage, IndexedDB, cache, file)`);
  }
  if (!fromA || !fromB) throw new Error("a site did not report");
});

export const tooMuchSiteDataKeepsThePrevious = check("a container whose sites store more than 64 MiB still seals its cookies and tabs at a lock, says so, and keeps the site data sealed before", async () => {
  if (!siteBox) throw new Error("needs the container from the check before");
  const [a, b] = siteOrigins();
  const sealed = (kind) => readFileSync(join(profile, "sealed", `${siteBox.keyring}.container-${siteBox.id}.${kind}`));
  const siteBefore = sealed("sitedata");
  const stateBefore = sealed("state");
  await command({ cmd: "new_container_tab", container: siteBox.id });
  await waitFor("container tab", async () => (await activeSession())?.id === siteBox.id);
  await command({ cmd: "navigate", input: `${a}/sitedata.html?big=${siteDataBigMarker}` });
  await waitFor("a large blob written", async () => (await activeTitle()) === "big written", 30000);
  await command({ cmd: "navigate", input: `${a}/sitedata.html` });
  await waitFor("read", async () => (await activeTitle())?.startsWith("read "));
  const inBox = async () => (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === siteBox.id);
  await command({ cmd: "passwords", action: { do: "lock_keyring", keyring: siteBox.keyring } });
  await waitFor("its tabs closed and its keyring locked", async () => {
    const s = await uiState();
    return !(await inBox()).length && s.passwords.keyrings.some((k) => k.id === siteBox.keyring && !k.unlocked);
  }, 15000);
  const notice = await noticeMatching("not its site data");
  if (!notice?.text.includes("64 MiB")) throw new Error(`the lock says: "${notice?.text}"`);
  // Its cookies and tabs were sealed again; its site data is exactly what it was.
  if (sealed("state").equals(stateBefore)) throw new Error("the cookies and tabs were not sealed again");
  if (!sealed("sitedata").equals(siteBefore)) throw new Error("the site data sealed before was replaced");
  const hits = siteDataHits();
  if (hits.length) throw new Error(`found in ${hits.join(", ")} while locked`);
  await command({ cmd: "dismiss_notice", id: notice.id });
  // The site data sealed before comes back.
  const from = siteDataReports.length;
  await unlockSiteBox();
  await reportFrom(from, a);
  await reportFrom(from, b);
  const all = (m) => [m, m, m, m].join(",");
  for (const r of siteDataReports.slice(from)) {
    const marker = r.origin === a ? siteDataMarkers[0] : siteDataMarkers[1];
    if (r.found !== all(marker)) throw new Error(`a page of ${r.origin} found "${r.found}"`);
  }
});

export const cookiesContainerMovesToEverything = check("a protected container at level \"cookies\" moved to \"everything\" seals its site data from its next lock", async () => {
  if (!sealedBox) throw new Error("needs the container from the checks before");
  const box = (await uiState()).containers.find((c) => c.id === sealedBox.id);
  if (box?.protection !== "cookies") throw new Error(`level ${box?.protection}`);
  const inBox = async () => (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === sealedBox.id);
  if (!(await inBox()).length) throw new Error("expected the container open with its tabs from the checks before");
  await command({ cmd: "set_container_protection", id: sealedBox.id, protection: "everything" });
  await waitFor("level everything", async () => (await uiState()).containers.find((c) => c.id === sealedBox.id)?.protection === "everything");
  // Going back is refused.
  await command({ cmd: "set_container_protection", id: sealedBox.id, protection: "cookies" });
  await sleep(300);
  if ((await uiState()).containers.find((c) => c.id === sealedBox.id)?.protection !== "everything") throw new Error("the level went back");
  const file = join(profile, "sealed", `${sealedBox.keyring}.container-${sealedBox.id}.sitedata`);
  if (existsSync(file)) throw new Error("site data was sealed before the lock");
  await command({ cmd: "passwords", action: { do: "lock_keyring", keyring: sealedBox.keyring } });
  await waitFor("its tabs closed and its keyring locked", async () => {
    const s = await uiState();
    return !(await inBox()).length && s.passwords.keyrings.some((k) => k.id === sealedBox.keyring && !k.unlocked);
  }, 15000);
  const notice = await noticeMatching("site data");
  if (notice) throw new Error(`the lock says: ${notice.text}`);
  if (!existsSync(file)) throw new Error("no site data was sealed at the lock after the change");
});

export const everythingSiteDataAtExit = check("a protected container at level \"everything\" open when the browser exits seals its latest site data", async () => {
  if (!siteBox) throw new Error("needs the container from the check before");
  const [a] = siteOrigins();
  await command({ cmd: "new_container_tab", container: siteBox.id });
  await waitFor("container tab", async () => (await activeSession())?.id === siteBox.id);
  await command({ cmd: "navigate", input: `${a}/sitedata.html?write=${siteDataExitMarker}` });
  await waitFor("written", async () => (await activeTitle()) === `written ${siteDataExitMarker}`);
  // Left reading, so the tab brought back after the restart does not write again.
  const m = siteDataExitMarker;
  await command({ cmd: "navigate", input: `${a}/sitedata.html` });
  await waitFor("read", async () => (await activeTitle()) === `read ${[m, m, m, m].join(",")}`);
});

export const noSiteDataTraces = check("a protected container's site data is only on disk sealed after exit", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  const hits = siteDataHits();
  if (hits.length) throw new Error(`found in ${hits.join(", ")}`);
  if (!existsSync(join(profile, "sealed", `${siteBox.keyring}.container-${siteBox.id}.sitedata`))) {
    throw new Error("no sealed site data was written, so the search proves nothing");
  }
});

export const everythingSiteDataAfterRestart = check("a protected container's site data sealed at exit comes back after a restart and an unlock", async () => {
  if (!siteBox) throw new Error("needs the container from the checks before the restart");
  const [a, b] = siteOrigins();
  const from = siteDataReports.length;
  // The tabs brought back read both origins as soon as they load.
  await unlockSiteBox();
  await reportFrom(from, a);
  await reportFrom(from, b);
  const all = (m) => [m, m, m, m].join(",");
  for (const r of siteDataReports.slice(from)) {
    const marker = r.origin === a ? siteDataExitMarker : siteDataMarkers[1];
    if (r.found !== all(marker)) throw new Error(`a page of ${r.origin} found "${r.found}" after the restart`);
  }
});
