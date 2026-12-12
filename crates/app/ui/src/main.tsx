// The UI page's entry point: receives what the browser pushes, keeps the page's layout
// classes in step with the state, and draws the sidebar (or the settings, or the
// first-run flow) here and the top bar, the surface and the dock in the windows this
// page opens.

import { createEffect, createRoot, createSignal, onCleanup, Show } from "solid-js";
import { produce, reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import type { UiState } from "./bindings/UiState";
import { send, subscribe } from "./app/bridge";
import { bodyClass } from "./app/childdoc";
import { mountDock } from "./layout/dock";
import { mountSearchCard, setSearchCard } from "./layout/searchcard";
import { requestAddressFocus, requestFind, setEscapeRequest } from "./app/focus";
import { copyText } from "./app/clipboard";
import { focusRegion, reportRegions } from "./app/regions";
import { activateHint, collectHints, endHints, filterHints, noHints, showHints } from "./app/hints";
import { askCaretBrowsing } from "./sheets/caret";
import { onPerform, perform } from "./overlays/menu/actions";
import { MenuLayer } from "./overlays/menu/layer";
import { notePress, onContextMenu, placeMenu } from "./overlays/menu/state";
import { PasswordLayer } from "./overlays/passwords/layer";
import { UploadLayer } from "./overlays/upload/layer";
import { onUploadMenu } from "./overlays/upload/state";
import { onRevealed } from "./overlays/passwords/reveal";
import { onBackupCode } from "./settings/backups";
import { onDiagnostics } from "./settings/diagnostics";
import "./overlays/passwords/settings";
import { onPasswordCard } from "./overlays/passwords/state";
import "./settings/builtin";
import { performSetting } from "./settings/registry";
import { SettingsView, showSettingsCategory } from "./settings/view";
import { Onboarding } from "./settings/onboarding";
import "./settings/shortcuts";
import "./plugins/settings";
import { onPlugins } from "./plugins/installed";
import { onImport } from "./settings/import";
import { onSites } from "./settings/sites";
import "./settings/plugins";
import { Sidebar } from "./sidebar/sidebar";
import { CardLayer } from "./overlays/sitecard/layer";
import { onSiteCard } from "./overlays/sitecard/state";
import { onBookmarks } from "./sidebar/bookmarks";
import { onBookmarkCard } from "./sheets/bookmark";
import { PluginModalLayer, onPluginModal, onPluginModalClosed } from "./plugins/modal";
import { onPluginMenu, onPluginTree } from "./plugins/state";
import { applyLook, closeTabs, setFavicons, setStatus, settleClosing, setUi, sidebarRight, ui } from "./app/store";
import "./styles/index.css";
import { mountSurface, onSurface, current, playing, visible } from "./layout/surface";
import { captureRows } from "./sidebar/tablist/glide";
import { onForeignDrag } from "./app/interact";
import { renameGroup } from "./sidebar/tablist/rows";
import { TopBar } from "./layout/titlebar";
import { mountTopBar, topBarDoc, topBarShown } from "./layout/topbar";
import { watchPeek } from "./sidebar/peek";
import { onHistory } from "./sheets/history";
import { onRemoteTabs } from "./sheets/remotetabs";

declare global {
  // The latest state, read by the end-to-end tests through DevTools. The UI page is
  // never reachable from web content.
  var state: UiState;
}

/** Resolves as `win` draws its next frame, which holds what this page has rendered. */
const drawn = (win: Window) => new Promise<void>((resolve) => win.requestAnimationFrame(() => resolve()));

// The browser covers the window until this page has drawn: the sidebar with the first
// state, and the top bar, which the browser opens as soon as this page subscribes.
const [stateShown, setStateShown] = createSignal(false);
createRoot(() =>
  createEffect(() => {
    const top = topBarDoc()?.defaultView;
    if (!stateShown() || !top) return;
    void Promise.all([drawn(window), drawn(top)]).then(() => send({ cmd: "ui_drawn" }));
  }),
);

/** The status line while Vim mode's insert mode lasts. */
const INSERT_MODE = "Insert mode: keys go to the page. Escape leaves it";

subscribe((message) => {
  if (message.type === "state") {
    globalThis.state = message;
    // Keyed by id: unchanged tabs keep their DOM nodes, changed fields update in place.
    const glide = captureRows();
    setUi(reconcile(message, { key: "id" }));
    // Solid updates the DOM synchronously; measure the new layout and animate from the old.
    glide();
    // A closed tab's row, collapsed while the browser closed it, goes with it.
    settleClosing();
    setStateShown(true);
  } else if (message.type === "bookmarks") {
    onBookmarks(message);
  } else if (message.type === "bookmark-card") {
    onBookmarkCard(message);
  } else if (message.type === "favicons") {
    // Sent before the state that first lists a new tab; a closed tab's is null.
    setFavicons(
      produce((all) => {
        for (const { tab, favicon } of message.favicons) {
          if (favicon === null) delete all[tab];
          else all[tab] = favicon;
        }
      }),
    );
  } else if (message.type === "status") {
    setStatus(message.text);
  } else if (message.type === "surface") {
    placeMenu(message);
    void onSurface(message);
  } else if (message.type === "site_card") {
    onSiteCard(message);
  } else if (message.type === "plugin_tree") {
    onPluginTree(message);
  } else if (message.type === "plugin_modal") {
    onPluginModal(message);
  } else if (message.type === "plugin_modal_closed") {
    onPluginModalClosed(message.token);
  } else if (message.type === "plugin_menu") {
    onPluginMenu(message);
  } else if (message.type === "password_card") {
    onPasswordCard(message);
  } else if (message.type === "upload_menu") {
    onUploadMenu(message);
  } else if (message.type === "password_revealed") {
    onRevealed(message);
  } else if (message.type === "backup_code") {
    onBackupCode(message);
  } else if (message.type === "diagnostics") {
    onDiagnostics(message);
  } else if (message.type === "plugins") {
    onPlugins(message);
  } else if (message.type === "import") {
    onImport(message);
  } else if (message.type === "sites") {
    onSites(message);
  } else if (message.type === "perform") {
    perform(message.action, message.target, message.value);
  } else if (message.type === "copy") {
    copyText(message.text);
  } else if (message.type === "history") {
    onHistory(message);
  } else if (message.type === "remote_tabs") {
    onRemoteTabs(message);
  } else if (message.type === "foreign_drag") {
    onForeignDrag(message.ids);
  } else if (message.type === "settingsCategory") {
    showSettingsCategory(message.id);
  } else if (message.type === "focus-find") {
    requestFind();
  } else if (message.type === "escape") {
    setEscapeRequest((n) => n + 1);
  } else if (message.type === "caret-ask") {
    askCaretBrowsing();
  } else if (message.type === "regions") {
    reportRegions(message.forward, message.interface);
  } else if (message.type === "focus-region") {
    focusRegion(message.region);
  } else if (message.type === "hints-collect") {
    collectHints();
  } else if (message.type === "hints-show") {
    showHints(message.labels, message.total, message.newTab);
  } else if (message.type === "hints-filter") {
    filterHints(message.typed, message.left);
  } else if (message.type === "hints-activate") {
    activateHint(message.index);
  } else if (message.type === "hints-end") {
    endHints();
  } else if (message.type === "hints-none") {
    noHints();
  } else if (message.type === "search_card") {
    setSearchCard(message.card);
  } else if (message.type === "vim-insert") {
    // Vim mode's insert mode, in the status line while it lasts.
    if (message.on) setStatus(INSERT_MODE);
    else setStatus((now) => (now === INSERT_MODE ? "" : now));
  } else {
    requestAddressFocus();
  }
});

/** What the surface over the window shows: the open menu, the cards, or the top bar's suggestions. */
function Surface(props: { doc: Document }) {
  bodyClass(props.doc, "light", () => ui.light);
  createEffect(() => applyLook(props.doc));
  // Animations start when the surface is shown, not while it is drawn out of sight.
  bodyClass(props.doc, "shown", visible);
  bodyClass(props.doc, "playing", playing);
  // The suggestions show only while the surface is theirs (a menu can take it).
  bodyClass(props.doc, "dropdown", () => current()?.dropdown === true);
  return (
    <>
      <MenuLayer doc={props.doc} />
      <CardLayer doc={props.doc} />
      <PluginModalLayer doc={props.doc} />
      <PasswordLayer doc={props.doc} />
      <UploadLayer doc={props.doc} />
      <div class="dropdown-layer" id="dropdown-layer" />
    </>
  );
}

// With "follow the system" on, the theme tracks the system's colour scheme, which
// Chromium reports to this page through prefers-color-scheme.
createRoot(() =>
  createEffect(() => {
    if (!ui.settings.followSystem) return;
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const light = !dark.matches;
      if (light !== ui.light) send({ cmd: "set_theme", light });
    };
    apply();
    dark.addEventListener("change", apply);
    onCleanup(() => dark.removeEventListener("change", apply));
  }),
);

// The browser fades the parts of a theme switch it draws itself unless the system asks
// for reduced motion, which only this page can see.
{
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const report = () => send({ cmd: "set_reduced_motion", reduced: reduced.matches });
  report();
  reduced.addEventListener("change", report);
}

// The browser draws with its high contrast theme while the system asks for more contrast
// or forces its colours, which only this page can see.
{
  const more = matchMedia("(prefers-contrast: more), (forced-colors: active)");
  const report = () => send({ cmd: "set_system_contrast", more: more.matches });
  report();
  more.addEventListener("change", report);
}

// Layout classes for the styles; set here, as the settings follow the sidebar's side too.
createRoot(() => {
  bodyClass(document, "right", sidebarRight);
  bodyClass(document, "top-bar", topBarShown);
});

// Menu actions this page carries out itself.
// A tab of the selection closes the whole selection.
onPerform("tab.close", (target) => {
  if (target?.kind !== "tab") return;
  closeTabs(ui.selection.includes(target.id) ? [...ui.selection] : [target.id]);
});
onPerform("group.rename", (target) => target?.kind === "group" && renameGroup(target.id));
for (const action of ["setting.toggle", "setting.choose", "setting.reset"]) {
  onPerform(action, (target, value) => target?.kind === "setting" && performSetting(action, target.key, value));
}
document.addEventListener("contextmenu", onContextMenu);
watchPeek();
document.addEventListener("pointerdown", notePress, true);

// The settings cover the whole window, so the compact layout never applies to them; a
// peeking sidebar is drawn wide (sidebar/peek.ts).
createRoot(() => {
  // A narrowing sidebar keeps the wide layout until it is narrow, so its edge cuts the
  // layout at the pace of the motion instead of leaving compact icons in a wide room.
  bodyClass(document, "compact", () => ui.compact && !ui.sidebarPeek && ui.sidebarNarrowing === null && !ui.settingsOpen);
  bodyClass(document, "light", () => ui.light);
  // The sidebar's page keeps the width of the layout it draws (compact or wide) while
  // the browser moves the sidebar's width: the overlay then clips the page instead of
  // squeezing the wide layout into a narrow sidebar for a few frames.
  createEffect(() => {
    const width = ui.settingsOpen ? null : (ui.sidebarNarrowing ?? ui.arrangement?.sidebar.size);
    if (width) document.body.style.setProperty("--sidebar-page-width", `${width}px`);
    else document.body.style.removeProperty("--sidebar-page-width");
  });
  createEffect(() => applyLook(document));
  // The wide layout slides in with a widening sidebar and out with a narrowing one, by
  // the difference of the two widths, instead of the sidebar's edge uncovering it.
  let lastSize: number | undefined;
  createEffect(() => {
    const size = ui.settingsOpen ? undefined : ui.arrangement?.sidebar.size;
    const narrowing = ui.sidebarNarrowing;
    const body = document.body;
    if (narrowing !== null && size !== undefined) {
      body.style.setProperty("--slide-shift", `${narrowing - size}px`);
      body.classList.remove("slide-in");
      body.classList.add("slide-out");
    } else if (size !== undefined && lastSize !== undefined && size > lastSize) {
      body.style.setProperty("--slide-shift", `${size - lastSize}px`);
      body.classList.remove("slide-out", "slide-in");
      void body.offsetWidth; // restart the animation
      body.classList.add("slide-in");
    } else {
      body.classList.remove("slide-out");
    }
    lastSize = size;
  });
  document.body.addEventListener("animationend", (e) => {
    if (e.target === document.body && e.animationName === "sidebar-slide-in") document.body.classList.remove("slide-in");
  });
});

render(
  () => (
    <Show when={ui.settingsOpen} fallback={<Sidebar />}>
      {/* On a new profile the settings open for the first-run flow instead. */}
      <Show when={ui.onboarding} fallback={<SettingsView />}>
        <Onboarding />
      </Show>
    </Show>
  ),
  document.body,
);

mountTopBar((doc) => <TopBar doc={doc} />);
mountSurface((doc) => <Surface doc={doc} />);
mountDock();
mountSearchCard();
