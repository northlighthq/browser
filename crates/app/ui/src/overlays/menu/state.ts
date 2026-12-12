// Context menus. The browser builds every menu from its menu model (`menus.rs`): this
// page only says what was right-clicked and draws the menu the browser sends back on
// the surface over the window (surface.tsx), for this page, the top bar, pages and the
// split view divider alike. Its panels are measured out of sight first and placed by
// the browser, which sizes the surface once for the menu and all its submenus. When
// there is no surface the browser shows the menu natively and this page only marks
// what it belongs to. A choice goes back to the browser by item id; the few actions
// this page carries out itself (renaming in place, closing a tab with its animation)
// come back as "perform" messages.
//
// A text field's menu leaves the keyboard focus in the field, so the field keeps its
// selection for cut, copy and paste; otherwise the focus moves into the menu and the
// browser gives it back to where it was when the menu closes.

import { createSignal, untrack } from "solid-js";
import type { MenuTarget } from "../../bindings/MenuTarget";
import type { UiMenu } from "../../bindings/UiMenu";
import type { UiPanel } from "../../bindings/UiPanel";
import type { UiSurface } from "../../bindings/UiSurface";
import { send } from "../../app/bridge";
import { settingTarget } from "../../settings/registry";
import { endSurface } from "../../layout/surface";
import { MOTION } from "../../app/motion";

/** How long a menu's closing animation runs, in ms; matches styles/menu.css. */
const MENU_CLOSE_MS = MOTION.exit;

// ------------------------------------------------------------------ opening

/** The element the open menu belongs to, marked while the menu is open. */
let invoker: HTMLElement | null = null;
/** Where the focus was before the menu opened. */
let returnFocus: HTMLElement | null = null;
/** The menu belongs to a text field, which keeps the focus. */
export let fieldTarget = false;
/** The menu was opened from the keyboard: its first item is highlighted at once. */
export let fromKeyboard = false;

// By tag name rather than `instanceof`: elements of the top bar's document belong to
// that window, whose classes are not this page's.
const isField = (el: Element): el is HTMLInputElement | HTMLTextAreaElement =>
  (el.tagName === "INPUT" && ["text", "search", "url", ""].includes((el as HTMLInputElement).type)) || el.tagName === "TEXTAREA";

/** What a right-click on `el` is about, and the element that stands for it. */
function targetOf(el: Element): [MenuTarget, HTMLElement | null] {
  if (isField(el)) {
    const start = el.selectionStart ?? 0;
    const end = el.selectionEnd ?? 0;
    const address = el.closest(".omnibox-wrap") !== null;
    return [{ kind: "field", address, selection: start !== end, empty: el.value === "" }, null];
  }
  const find = (selector: string) => el.closest<HTMLElement>(selector);
  let found: HTMLElement | null;
  if ((found = find("[data-setting]"))) {
    const target = settingTarget(found.dataset.setting ?? "");
    return [target ?? { kind: "settings" }, found];
  }
  if (find(".settings")) return [{ kind: "settings" }, null];
  if ((found = find(".tab[data-id], .tile[data-id], [data-tab]"))) {
    return [{ kind: "tab", id: Number(found.dataset.id ?? found.dataset.tab) }, found];
  }
  if ((found = find(".group-header[data-group]"))) return [{ kind: "group", id: Number(found.dataset.group) }, found];
  // The caret on the viewed workspace stands for the whole switcher (it opens the list).
  if ((found = find(".switch-caret"))) return [{ kind: "switcher" }, found.closest<HTMLElement>(".switcher")];
  if ((found = find("[data-workspace]"))) return [{ kind: "workspace", id: Number(found.dataset.workspace) }, found];
  if ((found = find(".switcher"))) return [{ kind: "switcher" }, found];
  if ((found = find(".profile"))) return [{ kind: "profile" }, found];
  if ((found = find(".new-container"))) return [{ kind: "container_picker" }, found];
  if ((found = find(".new-tab"))) return [{ kind: "new_tab_row" }, found];
  if ((found = find("[data-download]"))) return [{ kind: "download", id: Number(found.dataset.download) }, found];
  if (find(".downloads")) return [{ kind: "downloads" }, null];
  return [{ kind: "sidebar" }, null];
}

/**
 * What a press landed on while its menu was open. A button that opens a menu with a
 * click (the profile button, the container picker) closes it with the next click; the
 * press itself already moved the pointer off the menu, so only the press can tell.
 */
let pressedInvoker: Element | null = null;

/** Notes, from a document's `pointerdown` (capturing), whether the press was on what
 * the open menu belongs to. */
export function notePress(e: PointerEvent) {
  pressedInvoker = (e.target as Element | null)?.closest?.(".menu-target") ?? null;
}

/**
 * Opens the menu for whatever was right-clicked (or chosen with the menu key or
 * Shift+F10). Installed on the document, and on the top bar's (`topBar`), so no element
 * of this page ever shows Chromium's own menu.
 */
export function onContextMenu(e: MouseEvent, topBar = false) {
  e.preventDefault();
  const doc = (e.target as Node | null)?.ownerDocument ?? document;
  const el = e.target && (e.target as Node).nodeType === Node.ELEMENT_NODE ? (e.target as Element) : doc.body;
  if (el.closest(".menu")) return;
  const [target, row] = targetOf(el);
  // A click on a button (sent as an untrusted event) whose menu was open closes it.
  if (!e.isTrusted && row !== null && row === pressedInvoker) {
    pressedInvoker = null;
    dismiss();
    return;
  }
  // Keyboard-opened menus report no pointer position: open below the focused element.
  fromKeyboard = e.clientX === 0 && e.clientY === 0;
  let { clientX: x, clientY: y } = e;
  if (fromKeyboard) {
    const box = row && row.getBoundingClientRect().width > 0 ? row : (el as HTMLElement);
    const r = box.getBoundingClientRect();
    x = r.left + Math.min(16, r.width / 2);
    y = r.bottom;
  }
  invoker?.classList.remove("menu-target");
  invoker = row;
  fieldTarget = target.kind === "field";
  returnFocus = (doc.activeElement as HTMLElement | null) ?? null;
  send({ cmd: "open_menu", target, x: Math.round(x), y: Math.round(y), top_bar: topBar });
}
// ------------------------------------------------------------------ the open menu

/** Keyboard handlers of the open panels, the innermost last. */
export const panels: { key: (e: KeyboardEvent) => boolean }[] = [];

export const [shown, setShown] = createSignal<UiMenu | null>(null);
export const [closing, setClosing] = createSignal(false);
/** Menus this page closed itself, ignored if the browser still lists them. */
export let closedHere = -1;
export let openedAt = 0;

/** A menu is open on the surface; the documents it was opened from must not close sheets
 * or forget their state when the focus moves into it. */
export const menuOpen = () => shown() !== null;

/** A text field's menu holds the field's state while the focus visits the surface. */
export const fieldMenuOpen = () => shown() !== null && fieldTarget;

/**
 * Takes the menu down. Dismissed, it fades out; with `fade` false (an item was chosen)
 * it goes at once, as native menus do: the choice may change what is under the menu,
 * and a fade would play over a picture of how it was.
 */
export function finish(focusBack: boolean, fade = true) {
  const menu = untrack(shown);
  if (!menu) return;
  closedHere = menu.token;
  // A text field gets its focus back here; the browser gives it back to its view.
  if (focusBack) returnFocus?.focus({ preventScroll: true });
  if (!fade) {
    setShown(null);
    endSurface(menu.token, true);
    return;
  }
  setClosing(true);
  setTimeout(() => {
    if (untrack(shown)?.token === menu.token && untrack(closing)) {
      setShown(null);
      endSurface(menu.token, true);
    }
  }, MENU_CLOSE_MS);
}

/** Closes the menu without a choice; `refocus` gives the focus back to its opener. */
export function dismiss(refocus = false) {
  const menu = untrack(shown);
  if (!menu || untrack(closing)) return;
  finish(refocus);
  send({ cmd: "close_menu", menu: menu.token, refocus });
}

export function choose(id: number) {
  const menu = untrack(shown);
  if (!menu || untrack(closing)) return;
  // A text field gets its focus back before the browser cuts, copies or pastes there.
  // The choice goes first, so the browser runs it before it hears the surface is free.
  closedHere = menu.token;
  returnFocus?.focus({ preventScroll: true });
  send({ cmd: "choose_menu_item", menu: menu.token, item: id });
  finish(false, false);
}

/** Where the browser placed each panel, by the path of submenu rows leading to it. */
export const [placed, setPlaced] = createSignal<Map<string, UiPanel>>(new Map());
export const pathKey = (path: number[]) => path.join(".");

/** The submenus open now, by path; the surface covers the root and these. */
export const openSubs = new Map<string, number[]>();
let reportQueued = false;
/** Tells the browser which submenus are open, once for all the changes of a task. */
export function reportSubs(token: number) {
  if (reportQueued) return;
  reportQueued = true;
  queueMicrotask(() => {
    reportQueued = false;
    if (untrack(shown)?.token !== token) return;
    send({ cmd: "menu_panels", menu: token, open: [...openSubs.values()] });
  });
}

/** Notes when the menu now drawn opened (see `RELEASE_CHOOSE_MS` in panel.tsx). */
export function markOpened() {
  openedAt = performance.now();
}

/** Marks what the menu (drawn here or natively) belongs to while `open`. */
export function markInvoker(open: boolean) {
  invoker?.classList.toggle("menu-target", open);
  if (!open) invoker = null;
}

/** Takes in the panels' places the browser sent with a menu's surface. */
export function placeMenu(message: UiSurface) {
  if (message.dropdown || untrack(shown)?.token !== message.token) return;
  setPlaced(new Map(message.panels.map((p) => [pathKey(p.path), p])));
}

