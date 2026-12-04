// Site cards: the lock card (security, cookies, certificate, site data) and how both
// cards open from their icons in the sidebar and in the top bar.
//
// Cookies for the cards are set on localhost (`cardOrigin`), so that no other check sees
// them in 127.0.0.1's jar.
//
// Order: "clicking the address bar's icons" needs the active tab to show a web page with
// its shield (left by the shield checks). "site cards open from the top bar too" opens
// the lock card of the page the certificate check leaves. The HTTPS checks need openssl
// (see fixtures.mjs). Every check puts the address field back in the sidebar.
// The escape chord's checks open their own tabs and close them, and put the sidebar,
// the address field and the replacements setting back; the one in safe mode runs after
// shutdown.restartInSafeMode.

import { X509Certificate } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { origin, secure, certFingerprint, certProblem, cardOrigin, secretCookieValue } from "../lib/fixtures.mjs";
import { sleep, profile, display, findProgram, targets, waitFor, Session, check, ui, surf, uiState, command, atRest, activeTitle } from "../lib/harness.mjs";
import { centerOf, press, leftClick, rightClick } from "../lib/input.mjs";
import { nativeKeyboard } from "../lib/keyboard.mjs";
import { insideWindow, drawnCard, drawnMenu, openMenu, cardClosed, clickCardButton } from "../lib/surface.mjs";

export const iconsDoNotEditAddress = check("clicking the address bar's icons does not start editing the address", async () => {
  // Real mouse input on the lock and the shield, and beside the shield, in the sidebar
  // and in the top bar: the address field must not take the focus (it did while the
  // icons sat in its label).
  const bar = async () => {
    const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
    return new Session(t.webSocketDebuggerUrl);
  };
  const clickAt = async (session, at) => {
    for (const type of ["mousePressed", "mouseReleased"]) {
      await session.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
    }
  };
  for (const where of ["sidebar", "top"]) {
    await command({ cmd: "set_address_bar", position: where });
    const session = where === "top" ? await bar() : ui;
    await waitFor(`address bar in the ${where}`, () => session.eval("!!document.querySelector('.omnibox input')"));
    // As after typing an address: the field had the focus, then the page took it.
    // Chromium gives the focus back to a view's last focused element on a press there.
    const fieldThenPage = async () => {
      await command({ cmd: "focus_address_bar" });
      await waitFor("field focused", () => session.eval("document.activeElement?.matches('.omnibox input') ?? false"));
      const active = (await uiState()).active;
      await command({ cmd: "activate", id: active, focus: true });
      await waitFor("page focused", async () => !(await session.eval("document.hasFocus()")));
      await sleep(100);
    };
    for (const icon of [".omnibox .site-button", ".omnibox .shield"]) {
      await fieldThenPage();
      await waitFor(`${icon} shown`, () => session.call((icon) => !!document.querySelector(icon), icon));
      await clickAt(session, await centerOf(session, icon));
      await sleep(200);
      const focused = await session.eval("document.activeElement?.matches('.omnibox input') ?? false");
      if (focused) throw new Error(`clicking ${icon} in the ${where} focused the address field`);
      // The icons open site cards (checked below); this one is closed again.
      await waitFor(`${icon}'s card`, async () => (await uiState()).card);
      await press(surf, "Escape");
      await waitFor("card closed", async () => (await uiState()).card === null);
    }
    // Just left of the shield, in the gap between it and the field.
    await fieldThenPage();
    const beside = await session.eval(`(() => { const r = document.querySelector(".omnibox .shield").getBoundingClientRect();
      return { x: r.left - 3, y: r.top + r.height / 2 }; })()`);
    await clickAt(session, beside);
    await sleep(200);
    if (await session.eval("document.activeElement?.matches('.omnibox input') ?? false")) {
      throw new Error(`clicking beside the shield in the ${where} focused the address field`);
    }
    if (session !== ui) session.close();
  }
  await command({ cmd: "set_address_bar", position: "sidebar" });
});

export const lockCardHttp = check("the lock card says an http page is not secure and lists cookie names, never values", async () => {
  const value = secretCookieValue;
  await command({ cmd: "navigate", input: `${cardOrigin}/secret-cookie` });
  await waitFor("cookie set", async () => (await activeTitle()) === "secret cookie set");
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card", async () => (await uiState()).card?.card === "lock");
  const drawn = await waitFor("lock card with its cookies", async () => {
    const d = await drawnCard();
    return d && d.text.includes("cardcookie") ? d : null;
  });
  if (!insideWindow(drawn)) throw new Error(`the card is cut off: ${JSON.stringify(drawn)}`);
  if (!drawn.text.includes("Not secure")) throw new Error(`no "Not secure" in: ${drawn.text}`);
  // The value is in neither the card's document, the card's data nor the state.
  const html = await surf.eval("document.documentElement.outerHTML");
  const data = await ui.eval("JSON.stringify(globalThis.siteCard ?? null)");
  const state = await ui.eval("JSON.stringify(state)");
  for (const [where, text] of [["the card", html], ["the card's data", data], ["the state", state]]) {
    if (text.includes(value)) throw new Error(`the cookie value reached ${where}`);
  }
  if (!data.includes("cardcookie")) throw new Error("the card's data has no cookie names");
  // A press outside the card (on the surface's shadow margin) closes it.
  await leftClick(surf, { x: 2, y: 2 });
  await cardClosed();
});

export const clearSiteData = check("Clear site data in the lock card removes the site's cookie", async () => {
  await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?clearme=1` });
  await waitFor("cookie set", async () => (await activeTitle()) === "set clearme=1");
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card with the cookie", async () => (await drawnCard())?.text.includes("clearme"));
  await clickCardButton("Clear site data…");
  await waitFor("confirmation", async () => (await drawnCard())?.text.includes("You may be signed out"));
  await clickCardButton("Clear");
  await waitFor("cleared", async () => {
    const text = (await drawnCard())?.text ?? "";
    return text.includes("Site data cleared") && !text.includes("clearme") && !text.includes("cardcookie");
  });
  await press(surf, "Escape");
  await cardClosed();
  // The jar no longer sends it.
  await command({ cmd: "navigate", input: `${cardOrigin}/echo?cleared` });
  const title = await waitFor("echo", async () => {
    const t = await activeTitle();
    return t?.startsWith("echo cleared") ? t : null;
  });
  if (title.includes("clearme") || title.includes("cardcookie")) throw new Error(`still sent: ${title}`);
});

export const privateLockCard = check("a private tab's lock card shows and clears its own cookies, never the default jar's", async () => {
  await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?keepme=1` });
  await waitFor("default cookie", async () => (await activeTitle()) === "set keepme=1");
  const normalTab = (await uiState()).active;
  await command({ cmd: "new_private_tab" });
  await waitFor("private tab", async () => (await uiState()).active !== normalTab);
  const privateTab = (await uiState()).active;
  try {
    await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?privcookie=1` });
    await waitFor("private cookie", async () => (await activeTitle()) === "set privcookie=1");
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    const drawn = await waitFor("private lock card", async () => {
      const d = await drawnCard();
      return d && d.text.includes("privcookie") ? d : null;
    });
    if (drawn.text.includes("keepme")) throw new Error("the private card lists the default jar's cookie");
    if (!(await surf.eval(`document.querySelector(".site-card .card-session")?.textContent.includes("Private")`))) {
      throw new Error("the card does not say the tab is private");
    }
    await clickCardButton("Clear site data…");
    await waitFor("confirmation", async () => (await drawnCard())?.text.includes("You may be signed out"));
    await clickCardButton("Clear");
    await waitFor("cleared", async () => {
      const text = (await drawnCard())?.text ?? "";
      return text.includes("Site data cleared") && !text.includes("privcookie");
    });
    await press(surf, "Escape");
    await cardClosed();
  } finally {
    await command({ cmd: "close_tab", id: privateTab });
  }
  await command({ cmd: "activate", id: normalTab, focus: true });
  await command({ cmd: "navigate", input: `${cardOrigin}/echo?default` });
  const title = await waitFor("echo", async () => {
    const t = await activeTitle();
    return t?.startsWith("echo default") ? t : null;
  });
  if (!title.includes("keepme=1")) throw new Error(`the default jar lost its cookie: ${title}`);
});

export const cardsHangFromIcons = check("each site card opens from its own icon, in the sidebar and the top bar", async () => {
  await command({ cmd: "navigate", input: `${origin}/ads.html` });
  await waitFor("ads loaded and blocked", async () => {
    const st = await uiState();
    return st.url === `${origin}/ads.html` && !st.loading && st.shield.blocked >= 1;
  }, 15000);
  await ui.eval(`window.__presses = []; for (const t of ["pointerdown", "click"]) document.addEventListener(t, (e) =>
    window.__presses.push(t + ":" + (e.target.closest?.("button")?.className ?? e.target.tagName)), true); 1`);
  const icons = { lock: ".omnibox .site-button .icon-face", shield: ".omnibox .shield .icon-face" };
  const controls = { lock: ".omnibox .site-button", shield: ".omnibox .shield" };
  for (const where of ["sidebar", "top"]) {
    await command({ cmd: "set_address_bar", position: where });
    let session = ui;
    try {
      if (where === "top") {
        const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
        session = new Session(t.webSocketDebuggerUrl);
      }
      await waitFor(`icons in the ${where}`, () => session.call((shield, lock) => !!document.querySelector(shield)
        && !!document.querySelector(lock), icons.shield, icons.lock));
      let viewOrigin = null;
      // Both directions, and straight from one card to the other without closing it.
      for (const kind of ["lock", "shield", "lock", "shield"]) {
        // Measured at rest: the top bar slides in when it appears.
        await atRest(session);
        const face = await session.call((selector) => {
          const r = document.querySelector(selector).getBoundingClientRect();
          return { x: r.x, y: r.y, w: r.width, h: r.height };
        }, icons[kind]);
        await leftClick(session, await centerOf(session, controls[kind]));
        const seen = new Set();
        const drawn = await waitFor(`${kind} card from the ${where}`, async () => {
          seen.add(JSON.stringify((await uiState()).card));
          const ref = (await uiState()).card;
          const d = ref?.card === kind ? await drawnCard() : null;
          const data = d && JSON.parse(await ui.eval("JSON.stringify(globalThis.siteCard ?? null)"));
          return data?.card === kind ? { ...d, anchor: data.anchor } : null;
        }).catch(async (e) => {
          const presses = await ui.eval("JSON.stringify(window.__presses?.slice(-6))");
          throw new Error(`${e.message}; cards seen: ${[...seen].join(" ")}; presses ${presses}`);
        });
        // The browser's record of the icon is this icon: the view's origin it implies
        // is the same for both icons of the bar.
        const implied = { x: drawn.anchor[0] - Math.round(face.x), y: drawn.anchor[1] - Math.round(face.y) };
        viewOrigin ??= implied;
        if (Math.abs(implied.x - viewOrigin.x) > 1 || Math.abs(implied.y - viewOrigin.y) > 1) {
          throw new Error(`the ${kind} card in the ${where} is anchored elsewhere: ${JSON.stringify({ implied, viewOrigin, anchor: drawn.anchor, face })}`);
        }
        // The card spans its icon and hangs from it.
        const center = viewOrigin.x + face.x + face.w / 2;
        const inside = center >= drawn.left + 12 && center <= drawn.right - 12;
        const near = Math.min(center - drawn.left, drawn.right - center) <= 64;
        if (!inside || !near) {
          throw new Error(`the ${kind} card in the ${where} does not hang from its icon: ${JSON.stringify({ center, left: drawn.left, right: drawn.right })}`);
        }
      }
      // A click on the open card's own icon closes it rather than opening it again.
      await leftClick(session, await centerOf(session, controls.shield));
      await cardClosed();
      await sleep(300);
      if ((await uiState()).card !== null) throw new Error("the shield's second click opened its card again");
    } finally {
      if (session !== ui) session.close();
      if ((await uiState()).card) {
        await press(surf, "Escape");
        await cardClosed().catch(() => {});
      }
      await command({ cmd: "set_address_bar", position: "sidebar" });
    }
  }
});

export const noFocusAnimation = check("using a site card never plays the address bar's focus animation", async () => {
  await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?popcheck=1` });
  await waitFor("cookie set", async () => (await activeTitle()) === "set popcheck=1");
  await ui.eval(`window.__pops = 0; document.addEventListener("animationstart", (e) => {
    if (e.animationName === "focus-pop") window.__pops += 1; }, true); 1`);
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card", async () => (await drawnCard())?.text.includes("popcheck"));
  // Fold and unfold a section, open the confirmation and cancel it.
  const foldAt = await surf.eval(`(() => { const b = document.querySelector(".site-card [data-section='lock.cookies'] .card-fold");
    const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  await leftClick(surf, foldAt);
  await leftClick(surf, foldAt);
  await clickCardButton("Clear site data…");
  await clickCardButton("Cancel");
  await press(surf, "Escape");
  await cardClosed();
  await sleep(300);
  const pops = await ui.eval("window.__pops");
  const looks = await ui.eval(`document.querySelector(".omnibox").matches(":has(input:focus)")`);
  if (pops !== 0 || looks) throw new Error(`the address bar animated ${pops} times (focused look: ${looks})`);
});

export const deleteCookieAndCopyPem = check("a cookie can be deleted from the lock card, and a certificate copied as PEM", async () => {
  await command({ cmd: "navigate", input: `${cardOrigin}/set-cookie?dropme=1` });
  await waitFor("cookie set", async () => (await activeTitle()) === "set dropme=1");
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card with the cookie", async () => (await drawnCard())?.text.includes("dropme"));
  const at = await surf.eval(`(() => { const b = [...document.querySelectorAll(".site-card .cookie")]
    .find((c) => c.querySelector(".cookie-name").textContent === "dropme")?.querySelector("button");
    if (!b) return null; b.scrollIntoView({ block: "nearest" }); const r = b.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  await leftClick(surf, at);
  await waitFor("cookie gone from the card", async () => {
    const d = await drawnCard();
    return d && !d.text.includes("dropme") && d.text.includes("Cookies");
  });
  await press(surf, "Escape");
  await cardClosed();
  await command({ cmd: "navigate", input: `${cardOrigin}/echo?dropped` });
  const title = await waitFor("echo", async () => {
    const t = await activeTitle();
    return t?.startsWith("echo dropped") ? t : null;
  });
  if (title.includes("dropme")) throw new Error(`still sent: ${title}`);
  // Copy as PEM, on the https fixture: the text put on the clipboard is the certificate.
  if (!secure) throw new Error(certProblem);
  await command({ cmd: "navigate", input: `${secure}/search?q=pem` });
  await waitFor("secure page", async () => (await uiState()).url.startsWith(secure));
  await ui.eval(`window.__copied = null; window.addEventListener("copy", (e) => {
    window.__copied = e.clipboardData?.getData("text/plain") ?? null; }); 1`);
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("certificate section", async () => (await drawnCard())?.text.includes("Certificate"));
  const fold = await surf.eval(`(() => { const b = document.querySelector(".site-card [data-section='lock.certificate'] .card-fold");
    const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!(await surf.eval(`!!document.querySelector(".site-card [data-section='lock.certificate'].open")`))) await leftClick(surf, fold);
  // The surface grows to the unfolded card over a few frames; until then the button may
  // lie outside it.
  await waitFor("card drawn whole", drawnCard);
  const copyAt = await surf.eval(`(() => { const b = document.querySelector(".site-card .card-chain button");
    if (!b) return null; b.scrollIntoView({ block: "nearest" }); const r = b.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  await leftClick(surf, copyAt);
  const copied = await waitFor("copied", () => ui.eval("window.__copied"));
  const der = Buffer.from(copied.replace(/-----[^-]+-----/g, "").replace(/\s+/g, ""), "base64");
  if (new X509Certificate(der).fingerprint256 !== certFingerprint) throw new Error("the copied PEM is not the site's certificate");
  await press(surf, "Escape");
  await cardClosed();
});

export const certificateFingerprint = check("the lock card shows an https page's certificate with its real fingerprint", async () => {
  if (!secure) throw new Error(certProblem);
  await command({ cmd: "navigate", input: `${secure}/search?q=card` });
  await waitFor("secure page", async () => (await uiState()).url.startsWith(secure));
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("certificate section", async () => (await drawnCard())?.text.includes("Certificate"));
  if (!(await surf.eval(`!!document.querySelector(".site-card [data-section='lock.certificate'].open")`))) {
    const fold = await surf.eval(`(() => { const b = document.querySelector(".site-card [data-section='lock.certificate'] .card-fold");
      const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await leftClick(surf, fold);
  }
  const drawn = await waitFor("certificate", async () => {
    const d = await drawnCard();
    return d && d.text.includes("SHA-256") ? d : null;
  });
  const hash = await surf.eval(`document.querySelector(".site-card .card-hash").textContent.replace(/\\s+/g, "")`);
  if (hash !== certFingerprint) throw new Error(`fingerprint ${hash}, expected ${certFingerprint}`);
  if (!/127\.0\.0\.1/.test(drawn.text)) throw new Error(`the certificate's names are missing: ${drawn.text}`);
  await press(surf, "Escape");
  await cardClosed();
});

export const cardsFromTopBar = check("site cards open from the top bar too, below its address field", async () => {
  await command({ cmd: "set_address_bar", position: "top" });
  const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
  const bar = new Session(t.webSocketDebuggerUrl);
  try {
    await waitFor("address bar in the top bar", () => bar.eval("!!document.querySelector('.omnibox .site-button')"));
    await leftClick(bar, await centerOf(bar, ".omnibox .site-button"));
    const drawn = await waitFor("lock card from the top bar", drawnCard);
    if (!insideWindow(drawn)) throw new Error(`the card is cut off: ${JSON.stringify(drawn)}`);
    const field = await bar.eval(`(() => { const r = document.querySelector(".omnibox").getBoundingClientRect(); return { left: r.left, bottom: r.bottom }; })()`);
    if (drawn.top < field.bottom) throw new Error(`the card covers the address field: ${drawn.top} < ${field.bottom}`);
    if (await bar.eval("document.activeElement?.matches('.omnibox input') ?? false")) throw new Error("the address field took the focus");
    await press(surf, "Escape");
    await cardClosed();
  } finally {
    bar.close();
    await command({ cmd: "set_address_bar", position: "sidebar" });
  }
});

// The escape chord, Ctrl+Shift+L, sent to `session` (DevTools key events reach the
// browser's keyboard handlers before the page, as a user's keys do). DevTools
// modifiers: Ctrl 2, Shift 8.
const escapeChord = async (session) => {
  for (const type of ["rawKeyDown", "keyUp"]) {
    await session.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: 0x4c, nativeVirtualKeyCode: 0x4c, modifiers: 2 | 8 });
  }
};

// The escape chord's lock card on screen: the browser marked it (`escape`), and it
// shows the offer to turn replacements off or back on.
const escapeCard = (what) => {
  let seen = "";
  return waitFor(`the escape chord's lock card ${what}`, async () => {
    const ref = (await uiState()).card;
    const drawn = ref?.card === "lock" ? await drawnCard() : null;
    const data = drawn && JSON.parse(await ui.eval("JSON.stringify(globalThis.siteCard ?? null)"));
    const offer = data?.escape && (await surf.eval(`document.querySelector(".site-card .card-escape")?.innerText ?? null`));
    seen = `card ${JSON.stringify(ref)}, drawn ${!!drawn}, escape ${data?.escape}`;
    return offer ? { ...drawn, site: data.site, offer } : null;
  }).catch((e) => {
    throw new Error(`${e.message}; ${seen}`);
  });
};

const savedReplacements = () => {
  try {
    return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).replacements;
  } catch {
    return undefined;
  }
};

export const escapeChordEverywhere = check("Ctrl+Shift+L shows the browser's own lock card from the page, the UI page, a menu and the top bar, and turns replacements off and on", async () => {
  const url = `${origin}/one.html?escape`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("escape tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const pageTarget = await waitFor("escape tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  try {
    // The page tries to take the chord for itself.
    await page.eval(`window.__escapeSeen = 0; addEventListener("keydown", (e) => { if (e.keyCode === 76) { window.__escapeSeen++; e.preventDefault(); e.stopImmediatePropagation(); } }, true); 1`);
    await escapeChord(page);
    const fromPage = await escapeCard("from the page");
    if (fromPage.site !== "127.0.0.1") throw new Error(`the card is about ${fromPage.site}`);
    if (!insideWindow(fromPage)) throw new Error(`the card is cut off: ${JSON.stringify(fromPage)}`);
    if ((await page.eval("window.__escapeSeen")) !== 0) throw new Error("the page saw the escape chord");
    // Below the browser's own address field, which it hangs from.
    const field = await ui.eval(`(() => { const r = document.querySelector(".omnibox").getBoundingClientRect(); return { bottom: r.bottom }; })()`);
    if (fromPage.top < field.bottom) throw new Error(`the card covers the address field: ${fromPage.top} < ${field.bottom}`);

    // Turned off and back on from the card, and saved each time.
    if (!fromPage.offer.includes("Turn off")) throw new Error(`the offer reads "${fromPage.offer}"`);
    await clickCardButton("Turn off");
    await waitFor("replacements off", async () => (await uiState()).replacements === false && savedReplacements() === false);
    await waitFor("offer to turn back on", () => surf.eval(`document.querySelector(".site-card .card-escape")?.innerText.includes("Turn back on") ?? false`));
    await clickCardButton("Turn back on");
    await waitFor("replacements on", async () => (await uiState()).replacements === true && savedReplacements() === true);
    await press(surf, "Escape");
    await cardClosed();

    // From the UI page, with its own keyboard handler.
    await escapeChord(ui);
    await escapeCard("from the UI page");
    await press(surf, "Escape");
    await cardClosed();

    // From a menu on the surface: the menu makes way for the card.
    await rightClick(page, await centerOf(page, "body"));
    await openMenu("page");
    await waitFor("menu drawn", drawnMenu);
    await escapeChord(surf);
    await escapeCard("from a menu");
    if ((await uiState()).menu !== null) throw new Error("the menu stayed open under the card");
    await press(surf, "Escape");
    await cardClosed();

    // A lock card opened with a click is not the chord's.
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("lock card from its icon", async () => (await uiState()).card?.card === "lock" && (await drawnCard()));
    await atRest(surf);
    if (await surf.eval(`!!document.querySelector(".site-card .card-escape")`)) throw new Error("a clicked lock card offers to turn replacements off");
    await press(surf, "Escape");
    await cardClosed();

    // From the top bar, below its address field.
    await command({ cmd: "set_address_bar", position: "top" });
    const t = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
    const bar = new Session(t.webSocketDebuggerUrl);
    try {
      await waitFor("address bar in the top bar", () => bar.eval("!!document.querySelector('.omnibox .site-button')"));
      await atRest(bar);
      await escapeChord(bar);
      const fromBar = await escapeCard("from the top bar");
      const barField = await bar.eval(`(() => { const r = document.querySelector(".omnibox").getBoundingClientRect(); return { bottom: r.bottom }; })()`);
      if (fromBar.top < barField.bottom) throw new Error(`the card covers the top bar's address field: ${fromBar.top} < ${barField.bottom}`);
      await press(surf, "Escape");
      await cardClosed();
    } finally {
      bar.close();
      await command({ cmd: "set_address_bar", position: "sidebar" });
    }
  } finally {
    page.close();
    if ((await uiState()).card) {
      await press(surf, "Escape");
      await cardClosed();
    }
    if ((await uiState()).replacements === false) await command({ cmd: "set_replacements", enabled: true });
  }
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor("escape tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
});

export const escapeChordLeavesDialogs = check("Ctrl+Shift+L on a page that traps nothing changes nothing about its dialogs: a confirm() after it is shown and answered", async () => {
  const url = `${origin}/one.html?no-trap`;
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const pageTarget = await waitFor("tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  try {
    // Pressed only to look at the lock card: no fullscreen, no dialog, no flood.
    await escapeChord(page);
    await escapeCard("over a quiet page");
    await press(surf, "Escape");
    await cardClosed();
    await page.eval(`setTimeout(() => { window.answer = confirm("Delete this draft?"); }, 0); true`);
    const prompt = await waitFor("the page's confirm", async () => { const p = (await uiState()).prompt; return p?.kind === "confirm" && p; });
    await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "" });
    await waitFor("the confirm answered yes", async () => (await page.eval("window.answer")) === true && !(await uiState()).prompt);
  } finally {
    page.close();
    if ((await uiState()).card) {
      await press(surf, "Escape");
      await cardClosed();
    }
    if ((await uiState()).tabs.some((t) => t.id === tab.id)) await command({ cmd: "close_tab", id: tab.id });
  }
  await command({ cmd: "activate", id: before, focus: true });
});

export const escapeChordFreesThePage = check("Ctrl+Shift+L takes the page out of fullscreen, declines its waiting dialog, shows no more, and its lock card closes the tab without asking the page", async () => {
  const url = `${origin}/one.html?trap`;
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("trap tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const pageTarget = await waitFor("trap tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  try {
    // A tech-support page: fullscreen, "Leave this page?", then a dialog.
    await page.eval(`addEventListener("beforeunload", (e) => { e.preventDefault(); e.returnValue = ""; }); document.documentElement.requestFullscreen().then(() => true, (e) => String(e))`, true);
    await waitFor("page fullscreen", () => page.eval("!!document.fullscreenElement"));
    await page.eval(`setTimeout(() => { window.answer = confirm("Call support now"); }, 0); true`);
    await waitFor("the page's dialog", async () => (await uiState()).prompt?.kind === "confirm");
    // The page waits for its dialog, so the chord comes from the UI page.
    await escapeChord(ui);
    await escapeCard("over the trap");
    await waitFor("the dialog declined", async () => (await uiState()).prompt === null && (await page.eval("window.answer")) === false);
    await waitFor("fullscreen left", async () => !(await page.eval("!!document.fullscreenElement")));
    await page.eval(`setTimeout(() => { window.again = confirm("Call support now"); }, 0); true`);
    await waitFor("no more dialogs", () => page.eval("window.again === false"));
    if ((await uiState()).prompt) throw new Error("a dialog was shown after the escape chord");
    await clickCardButton("Close this tab");
    await waitFor("the tab closed without asking", async () => { const x = await uiState(); return !x.tabs.some((t) => t.id === tab.id) && !x.prompt; });
  } finally {
    page.close();
    if ((await uiState()).card) {
      await press(surf, "Escape");
      await cardClosed();
    }
    if ((await uiState()).tabs.some((t) => t.id === tab.id)) await command({ cmd: "close_tab", id: tab.id });
  }
  await command({ cmd: "activate", id: before, focus: true });
});

export const escapeChordCompact = check("Ctrl+Shift+L in the compact sidebar widens it and shows the lock card, on a new tab too", async () => {
  const url = `${origin}/one.html?escape-compact`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const pageTarget = await waitFor("tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  let blank = null;
  try {
    await command({ cmd: "set_compact", compact: true });
    await waitFor("compact sidebar", async () => (await uiState()).compact && (await ui.eval("innerWidth")) === 52);
    // The real keyboard where there is one: the focus is in the page.
    const keyboard = display && findProgram("xdotool") ? nativeKeyboard() : null;
    if (keyboard) keyboard.press("ctrl+shift+l");
    else await escapeChord(page);
    const card = await escapeCard("from the compact sidebar");
    if ((await uiState()).compact) throw new Error("the sidebar stayed compact");
    if (!insideWindow(card)) throw new Error(`the card is cut off: ${JSON.stringify(card)}`);
    const field = await ui.eval(`(() => { const r = document.querySelector(".omnibox").getBoundingClientRect(); return { right: r.right, bottom: r.bottom, view: innerWidth }; })()`);
    if (field.right > field.view) throw new Error(`the address field is cut off: ${JSON.stringify(field)}`);
    if (card.top < field.bottom) throw new Error(`the card covers the address field: ${card.top} < ${field.bottom}`);
    await press(surf, "Escape");
    await cardClosed();
    if (!keyboard) console.log("note: no own display or xdotool; the escape chord was sent through DevTools only");

    // A new tab has no lock in the address bar: the card hangs from the bar's icon.
    await command({ cmd: "new_tab" });
    blank = await waitFor("new tab", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.id !== tab.id && t.url === "about:blank"); });
    // The new tab gives the address field the focus. The chord sent through DevTools to
    // the focused field of the UI page opened no card (the real keyboard's does), so
    // without the real keyboard the field is left first.
    await waitFor("address field focused", () => ui.eval("document.activeElement?.matches('.omnibox input') ?? false"));
    if (keyboard) {
      keyboard.press("ctrl+shift+l");
    } else {
      await ui.eval("document.activeElement.blur(), 1");
      await escapeChord(ui);
    }
    const onBlank = await escapeCard("on a new tab");
    if (onBlank.site !== "about") throw new Error(`the card is about ${onBlank.site}`);
    await press(surf, "Escape");
    await cardClosed();
  } finally {
    page.close();
    if ((await uiState()).card) {
      await press(surf, "Escape");
      await cardClosed();
    }
    await command({ cmd: "set_compact", compact: false });
  }
  for (const id of [blank?.id, tab.id].filter((id) => id !== undefined)) {
    await command({ cmd: "close_tab", id });
    await waitFor("tab closed", async () => !(await uiState()).tabs.some((t) => t.id === id));
  }
});

// After shutdown.restartInSafeMode: the card says that safe mode is on.
export const escapeChordInSafeMode = check("in safe mode the escape chord's lock card says so", async () => {
  await escapeChord(ui);
  const card = await escapeCard("in safe mode");
  if (!card.offer.includes("Safe mode")) throw new Error(`the offer reads "${card.offer}"`);
  await press(surf, "Escape");
  await cardClosed();
});
