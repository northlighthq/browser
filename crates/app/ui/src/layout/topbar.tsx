// The top bar: the navigation buttons and the address bar above the pages, when the
// address bar is set to the top. The browser shows it in a window this page opens with
// `window.open`. That window shares this page's renderer process (a second UI page
// would start another one), and this page draws into its document directly, so both
// regions run one script with one state.

import { createSignal, type JSX } from "solid-js";
import { DelegatedEvents, delegateEvents, render } from "solid-js/web";
import { onContextMenu } from "../overlays/menu";
import { ui } from "../app/store";

declare global {
  // Called by the browser process (`ensure_top_bar` in shell.rs) as a user gesture:
  // Chromium lets a page open a window only during one, and the bar must also open at
  // startup, when the user did nothing. Web content never reaches this page.
  var openTopBar: () => boolean;
}

/** The window name the browser accepts for the top bar; `TOP_BAR_NAME` in shell.rs. */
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
    const bar = window.open("", TOP_BAR_NAME);
    if (!bar) return false;
    opened = true;
    const doc = bar.document;
    doc.documentElement.lang = document.documentElement.lang;
    doc.title = "Browser top bar";
    // The blank window inherits this page's Content-Security-Policy, which allows
    // exactly these style elements by hash; copies of them carry the same styles.
    for (const style of document.querySelectorAll("style")) doc.head.append(doc.importNode(style, true));
    // Solid listens for most events once per document; this is a second document.
    delegateEvents([...DelegatedEvents], doc);
    doc.body.classList.add("topbar");
    doc.addEventListener("contextmenu", (e) => onContextMenu(e, true));
    render(() => content(doc), doc.body);
    setTopBarDoc(doc);
    return true;
  };
}
