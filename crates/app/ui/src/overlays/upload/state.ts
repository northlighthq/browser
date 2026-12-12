// The upload menu (shell/upload_menu.rs): what a page's request for files shows when the
// user chose it in the settings. The browser decides what it offers and hands the page
// the file; this page draws the menu on the surface, next to the page's file input, and
// reports what the user picked. A link typed here goes to the browser once; the menu
// never shows a full address back, only the site a file comes from.

import { createSignal, untrack } from "solid-js";
import type { UiUploadBody } from "../../bindings/UiUploadBody";
import type { UiUploadMenu } from "../../bindings/UiUploadMenu";
import type { UploadAction } from "../../bindings/UploadAction";
import { send } from "../../app/bridge";
import { endSurface } from "../../layout/surface";
import { MOTION } from "../../app/motion";

declare global {
  // The open menu's contents, for the end-to-end tests (never a path or a full address).
  var uploadMenu: UiUploadMenu | undefined;
}

/** How long the menu's closing animation runs, in ms; the menus' (styles/menu.css). */
const CLOSE_MS = MOTION.exit;

export type Menu = { token: number; body: UiUploadBody };

export const [menu, setMenu] = createSignal<Menu | null>(null);
export const [closing, setClosing] = createSignal(false);

/** Takes in the menu the browser sent; `body: null` closes it. */
export function onUploadMenu(message: UiUploadMenu) {
  const now = untrack(menu);
  if (message.body === null) {
    globalThis.uploadMenu = undefined;
    if (now?.token !== message.token) return;
    setClosing(true);
    setTimeout(() => {
      if (untrack(menu)?.token === message.token && untrack(closing)) {
        setMenu(null);
        setClosing(false);
        endSurface(message.token, true);
      }
    }, CLOSE_MS);
    return;
  }
  globalThis.uploadMenu = message;
  if (now && now.token !== message.token) endSurface(now.token, false);
  if (now?.token !== message.token) setClosing(false);
  setMenu({ token: message.token, body: message.body });
}

/** Bytes as the menu shows them. */
export function byteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Reports what the user did on menu `token`. */
export const act = (token: number, action: UploadAction) => send({ cmd: "upload_menu", token, action });
