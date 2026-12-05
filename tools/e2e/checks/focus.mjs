// The keyboard focus after something drawn on the surface closes: menus, site cards,
// password cards and the login dropdown. The surface takes the focus while a menu or a
// card is open; once it is put away, a key pressed on the real keyboard must reach the
// document that had the focus before, not get lost.
//
// Order: after the password checks, which leave the Passwords keyring unlocked with one
// saved login and a tab of the default session active; these checks leave it so, with
// the settings closed and no tab added. They need the isolated display and xdotool
// (lib/keyboard.mjs).

import { loginUser, origin, vaultPassword } from "../lib/fixtures.mjs";
import { sleep, targets, waitFor, Session, check, ui, surf, uiState, command, activeTitle } from "../lib/harness.mjs";
import { centerOf, leftClick, rightClick } from "../lib/input.mjs";
import { keyReaches, nativeClickUi, nativeKeyboard } from "../lib/keyboard.mjs";
import { emptySpace } from "../lib/sidebar.mjs";
import { cardClosed, clickRow, drawnCard, drawnMenu, menuClosed, openMenu, surfaceAway } from "../lib/surface.mjs";
import {
  clickInPasswordCard, drawnPassword, openLogin, passwordCardGone, passwordsKeyring, staysQuiet, typeInPage,
  typeInPasswordCard,
} from "./passwords.mjs";

/** The centre of the first button of the UI page whose text includes `text`. */
const buttonIn = (text) => waitFor(`"${text}" button`, () => ui.call((text) => {
  const b = [...document.querySelectorAll("button")].find((b) => b.textContent.includes(text));
  if (!b) return null;
  b.scrollIntoView({ block: "nearest" });
  const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
}, text));

/**
 * Opens the login page in the active tab, which must be in the default session: the saved
 * login is there, and a container's tab offers none of its logins.
 */
const openDefaultLogin = async () => {
  const page = await openLogin();
  const s = await uiState();
  const session = s.tabs.find((t) => t.id === s.active)?.session;
  if (session?.kind !== "default") {
    page.close();
    throw new Error(`the active tab is in a ${session?.kind ?? "missing"} session, not the default one with the saved login`);
  }
  return page;
};

/**
 * Gives the active tab's page the keyboard focus, as a click in it would, and waits until
 * it has kept it for 300 ms: a navigation just started may still move the focus.
 */
const focusPage = async (page) => {
  for (let attempt = 0; attempt < 5; attempt++) {
    await command({ cmd: "activate", id: (await uiState()).active, focus: true });
    if (!(await waitFor("the page focused", () => page.eval("document.hasFocus()"), 2000).catch(() => false))) continue;
    await sleep(300);
    if (await page.eval("document.hasFocus()")) return;
  }
  throw new Error("the page never kept the keyboard focus");
};

/** Gives the sidebar the keyboard focus with a real click on its empty space. */
const focusSidebar = async () => {
  await nativeClickUi(await emptySpace());
  await waitFor("the UI focused", () => ui.eval("document.hasFocus()"));
  return null;
};

/** Opens the settings on Passwords & keys, with the focus in them from a real click. */
const passwordSettings = async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await leftClick(ui, await buttonIn("Passwords & keys"));
  await waitFor("keyring listed", () => ui.eval(`!!document.querySelector(".passwords-keyring")`));
  // The ways to unlock, folded under the keyring.
  if (!(await ui.eval(`!!document.querySelector(".ways-toggle.open")`))) await leftClick(ui, await centerOf(ui, ".ways-toggle"));
  await nativeClickUi(await centerOf(ui, ".settings-nav-title"));
  await waitFor("the settings focused", () => ui.eval("document.hasFocus()"));
};

/**
 * A check that the focus is in the `expected` document (`page` or `ui`) before `open`
 * shows something on the surface and again after `close` puts it away; `after` checks
 * what else the focus coming back did. `prepare` returns the page's DevTools session,
 * or null when the case has no page.
 */
const focusReturns = (what, expected, { prepare, open, close, after, cleanup }) =>
  check(`the keyboard focus goes back to the ${expected === "ui" ? "browser UI" : "page"} after ${what}`, async () => {
    const keyboard = nativeKeyboard();
    let page = null;
    try {
      page = await prepare();
      const sessions = { ui, surface: surf, ...(page ? { page } : {}) };
      const reached = async (when) => {
        const got = await keyReaches(keyboard, sessions);
        if (got !== expected) throw new Error(`${when}: a key reached ${got ?? "no document"}, not the ${expected}`);
      };
      await reached("before");
      await open(keyboard, page);
      await close(keyboard, page);
      await reached("after it closed");
      await after?.();
    } finally {
      await cleanup?.();
      page?.close();
    }
  });

const menuPage = async () => {
  const url = `${origin}/menu.html`;
  await command({ cmd: "navigate", input: url });
  await waitFor("menu page", async () => (await activeTitle()) === "Fixture Menu");
  const page = new Session((await targets()).find((t) => t.url === url).webSocketDebuggerUrl);
  await focusPage(page);
  return page;
};

export const afterPageMenu = focusReturns("a page menu's item is chosen with a click", "page", {
  prepare: menuPage,
  open: async (_, page) => {
    await rightClick(page, await centerOf(page, "#l"));
    await openMenu("link");
    await waitFor("menu drawn", () => drawnMenu());
  },
  close: async () => {
    if (!(await clickRow("Copy link address"))) throw new Error("no Copy link address row");
    await menuClosed();
    await surfaceAway();
  },
});

export const afterTabMenu = focusReturns("a tab's menu is closed with Escape", "ui", {
  prepare: focusSidebar,
  open: async () => {
    await rightClick(ui, await centerOf(ui, `.tab[data-id="${(await uiState()).active}"]`));
    await openMenu("tab");
    await waitFor("menu drawn", () => drawnMenu());
  },
  close: async (keyboard) => {
    keyboard.press("Escape");
    await menuClosed();
    await surfaceAway();
  },
});

export const afterSiteCard = focusReturns("the lock card is closed with Escape", "ui", {
  prepare: async () => {
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("page", async () => (await activeTitle()) === "Fixture One");
    return focusSidebar();
  },
  open: async () => {
    await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
    await waitFor("lock card drawn", () => drawnCard());
  },
  close: async (keyboard) => {
    keyboard.press("Escape");
    await cardClosed();
  },
});

export const afterSaveCard = focusReturns("the save card is answered with Not now", "page", {
  prepare: async () => {
    const page = await openDefaultLogin();
    await focusPage(page);
    return page;
  },
  open: async (_, page) => {
    await typeInPage(page, "#user", `${loginUser}-other`);
    await typeInPage(page, "#pass", "not-saved");
    await leftClick(page, await centerOf(page, "#go"));
    await waitFor("save card", async () => (await drawnPassword())?.text.includes("Save password for"));
  },
  close: async () => {
    await clickInPasswordCard("button", "Not now");
    await passwordCardGone();
  },
});

export const afterDropdown = focusReturns("a login is chosen in the dropdown with a click", "page", {
  prepare: async () => {
    const page = await openDefaultLogin();
    await focusPage(page);
    return page;
  },
  open: async (_, page) => {
    await leftClick(page, await centerOf(page, "#user"));
    await waitFor("dropdown", async () => {
      const c = await drawnPassword();
      return c?.dropdown && c.text.includes("alice");
    }).catch(async (e) => {
      const state = await uiState();
      const facts = {
        drawn: await drawnPassword(),
        active: await page.eval("document.activeElement?.id ?? null"),
        pageFocused: await page.eval("document.hasFocus()"),
        url: await page.eval("location.href"),
        card: state.card,
        prompt: state.prompt,
      };
      throw new Error(`${e.message}; ${JSON.stringify(facts)}`);
    });
    // A choice is taken only once the dropdown has been on screen for a moment.
    await sleep(400);
  },
  close: async (_, page) => {
    await clickInPasswordCard(".login-row", "alice");
    await waitFor("filled", async () => (await page.eval("user.value")) === loginUser);
    await passwordCardGone();
  },
});

export const afterSettingsVault = focusReturns("the keyring is unlocked from the settings", "ui", {
  prepare: async () => {
    await passwordSettings();
    return null;
  },
  open: async () => {
    await leftClick(ui, await buttonIn("Lock"));
    await waitFor("locked", async () => !(await passwordsKeyring())?.unlocked);
    await leftClick(ui, await buttonIn("Unlock"));
    await waitFor("password prompt", async () => (await drawnPassword())?.text.includes("Use a recovery code instead"));
  },
  close: async () => {
    await typeInPasswordCard(0, vaultPassword);
    await clickInPasswordCard("button", "Unlock");
    await passwordCardGone();
    await waitFor("unlocked", async () => (await passwordsKeyring())?.unlocked);
  },
  cleanup: () => command({ cmd: "set_settings_open", open: false }),
});

export const afterTpmCard = focusReturns("the TPM access card is closed", "ui", {
  prepare: async () => {
    await passwordSettings();
    return null;
  },
  open: async () => {
    await leftClick(ui, await buttonIn("This computer's TPM"));
    await waitFor("access card", async () => /Grant access|Log out and back in/.test((await drawnPassword())?.text ?? ""));
  },
  close: async () => {
    const text = (await drawnPassword()).text;
    await clickInPasswordCard("button", text.includes("Grant access") ? "Cancel" : "Close");
    await passwordCardGone();
  },
  cleanup: () => command({ cmd: "set_settings_open", open: false }),
});

export const afterCardOverLoginField = focusReturns("a card over a focused login field is cancelled", "page", {
  prepare: async () => {
    const page = await openDefaultLogin();
    await focusPage(page);
    return page;
  },
  open: async (_, page) => {
    // The user name field has the focus (its dropdown shows) when a card asks for an
    // unlock method, as revealing a saved password does.
    await leftClick(page, await centerOf(page, "#user"));
    await waitFor("dropdown", async () => (await drawnPassword())?.dropdown);
    const login = (await uiState()).passwords.logins?.find((l) => l.username === loginUser)
      ?? (await command({ cmd: "passwords", action: { do: "show_logins", open: true } }),
        await waitFor("logins", async () => (await uiState()).passwords.logins?.find((l) => l.username === loginUser)));
    await command({ cmd: "passwords", action: { do: "reveal", id: login.id } });
    await waitFor("confirmation asked", async () => (await drawnPassword())?.text.includes("Confirm it is you"));
  },
  close: async () => {
    await clickInPasswordCard("button", "Cancel");
    await passwordCardGone();
  },
  // The field gets the focus back without the user choosing it: no dropdown again.
  after: () => staysQuiet(1000, "a dropdown when the focus came back"),
  cleanup: () => command({ cmd: "passwords", action: { do: "show_logins", open: false } }),
});
