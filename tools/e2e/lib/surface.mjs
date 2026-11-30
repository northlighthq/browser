// The surface over the window: the menus and site cards the UI page draws on it, read
// from its document and clicked as a user does.

import { sleep, waitFor, surf, uiState, command, atRest } from "./harness.mjs";
import { leftClick } from "./input.mjs";

// Context menus: the open menu is part of the state. The UI page draws every menu on
// the surface over the window (a popup of the UI page, a DevTools target of its own),
// where its rows are clicked as a user does; items are also chosen through the command
// the UI page sends.
export const findItem = (items, label) => {
  for (const item of items) {
    if (item.kind === "action" && item.label === label) return item;
    const found = item.kind === "submenu" && findItem(item.items, label);
    if (found) return found;
  }
  return null;
};

export const labelsOf = (items) => items.flatMap((i) => (i.kind === "separator" ? [] : i.kind === "submenu" ? [i.label, ...labelsOf(i.items)] : [i.label]));

export const openMenu = (context) => waitFor(`${context} menu`, async () => { const m = (await uiState()).menu; return m?.context === context ? m : null; });

export const menuClosed = () => waitFor("menu closed", async () => (await uiState()).menu === null);

/** The open menu's root panel as drawn on the surface, in window coordinates, once shown. */
export const drawnMenu = (selector = ".menu-layer > .menu:not(.closing)") => surf.eval(`(() => {
  const m = document.querySelector(${JSON.stringify(selector)}), place = document.body.dataset.place;
  if (!m || !place || !document.body.classList.contains("shown")) return null;
  const [x, y, , , ww, wh] = JSON.parse(place), r = m.getBoundingClientRect();
  // On the surface itself too: what lies outside it is not shown.
  const onSurface = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
  if (!onSurface) return null;
  return { left: x + r.left, top: y + r.top, right: x + r.right, bottom: y + r.bottom, ww, wh, onSurface, role: m.getAttribute("role") }; })()`);

export const insideWindow = (r) => r.onSurface && r.left >= 0 && r.top >= 0 && r.right <= r.ww && r.bottom <= r.wh;

/** The surface is put away: nothing drawn on it, no snapshot kept. */
export const surfaceAway = () => waitFor("surface put away", () => surf.eval(`!document.body.dataset.place && !document.body.classList.contains("shown")
  && !document.querySelector(".menu-layer > .menu, .dropdown-layer .suggestions")`));
/** Clicks the row labelled `label` of the menu drawn on the surface, with mouse input. */

export const clickRow = async (label) => {
  const at = await surf.eval(`(() => { const row = [...document.querySelectorAll(".menu-layer > .menu:not(.closing) .menu-item")]
    .find((r) => r.querySelector(".menu-text")?.textContent === ${JSON.stringify(label)});
    if (!row) return null; const r = row.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!at) return false;
  for (const type of ["mousePressed", "mouseReleased"]) {
    await surf.send("Input.dispatchMouseEvent", { type, x: at.x, y: at.y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
  }
  return true;
};

export const chooseItem = async (menu, label) => {
  const item = findItem(menu.items, label);
  if (!item) throw new Error(`no "${label}" in ${JSON.stringify(labelsOf(menu.items))}`);
  if (!item.enabled) throw new Error(`"${label}" is disabled`);
  await command({ cmd: "choose_menu_item", menu: menu.token, item: item.id });
  await menuClosed();
};

// Site cards: the shield and the lock open cards drawn on the surface over the window.
/** The open site card as drawn on the surface, in window coordinates, once shown. */
export const drawnCard = () => surf.eval(`(() => {
  const c = document.querySelector(".card-layer .site-card.placed:not(.closing)"), place = document.body.dataset.place;
  if (!c || !place || !document.body.classList.contains("shown")) return null;
  const [x, y, , , ww, wh] = JSON.parse(place), r = c.getBoundingClientRect();
  const onSurface = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
  if (!onSurface) return null;
  return { left: x + r.left, top: y + r.top, right: x + r.right, bottom: y + r.bottom, ww, wh, onSurface, text: c.innerText }; })()`);

export const cardClosed = async () => {
  await waitFor("card closed", async () => (await uiState()).card === null);
  await surfaceAway();
};

/** Clicks the button labelled `label` in the card on the surface, with mouse input. */
export const clickCardButton = async (label) => {
  // The card settles first: a section folding resizes it and the surface follows.
  await atRest(surf);
  await sleep(250);
  const at = await surf.eval(`(() => { const b = [...document.querySelectorAll(".site-card button")]
    .find((b) => b.textContent.trim() === ${JSON.stringify(label)});
    if (!b) return null; b.scrollIntoView({ block: "nearest" });
    const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!at) throw new Error(`no "${label}" button in the card`);
  await leftClick(surf, at);
};
