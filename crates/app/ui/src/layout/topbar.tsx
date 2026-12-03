// The top bar: the navigation buttons and the address bar above the pages, when the
// address bar is set to the top. The browser shows it in a window this page opens with
// `window.open`. That window shares this page's renderer process (a second UI page
// would start another one), and this page draws into its document directly, so both
// regions run one script with one state.

import { createSignal, type JSX } from "solid-js";
import { render } from "solid-js/web";
import { openChildDocument } from "../app/childdoc";
import { notePress, onContextMenu } from "../overlays/menu/state";
import { ui } from "../app/store";

declare global {
  // Called by the browser process (`ensure_top_bar` in shell/top_bar.rs) as a user
  // gesture: Chromium lets a page open a window only during one, and the bar must also
  // open at startup, when the user did nothing. Web content never reaches this page.
  var openTopBar: () => boolean;
}

/** The window name the browser accepts for the top bar; `TOP_BAR_NAME` in
 * shell/top_bar.rs. */
const TOP_BAR_NAME = "browser-top-bar";

/** The top bar's document, once it is open. */
export const [topBarDoc, setTopBarDoc] = createSignal<Document | null>(null);

/** The address bar and the navigation buttons are in the top bar, not the sidebar. */
export const topBarShown = () => ui.settings.addressBar === "top";

/**
 * Lets the browser open the top bar, with `content` drawn into it. The browser asks
 * once, the first time the address bar is set to the top; the window then stays open
 * and the browser hides it while the address bar is in the sidebar.
 */
export function mountTopBar(content: (doc: Document) => JSX.Element) {
  let opened = false;
  globalThis.openTopBar = () => {
    if (opened) return true;
    const doc = openChildDocument(TOP_BAR_NAME, "Browser top bar", "topbar");
    if (!doc) return false;
    opened = true;
    doc.addEventListener("contextmenu", (e) => onContextMenu(e, true));
    doc.addEventListener("pointerdown", notePress, true);
    render(() => content(doc), doc.body);
    setTopBarDoc(doc);
    return true;
  };
}
