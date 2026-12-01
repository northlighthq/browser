// The dock of developer tools: its header (name, tools, side toggle, close button) and
// its splitter. The browser lays the dock out beside or below the pages and shows the
// tools (Chromium's DevTools) under the header; this page draws the header and the
// splitter into two windows it opens with `window.open`, like the top bar, so they
// share this page's renderer and state.
//
// While the dock slides in or out, the browser hides DevTools and the header fills the
// whole dock: it then draws the dock's body and its four rounded corners itself.

import { createEffect, type JSX } from "solid-js";
import { DelegatedEvents, delegateEvents, render } from "solid-js/web";
import { send } from "../app/bridge";
import { CloseIcon, CodeIcon, PanelBottomIcon, PanelRightIcon } from "../components/icons";
import { ui } from "../app/store";

declare global {
  // Called by the browser process (`ensure_dock_parts` in shell.rs) as user gestures,
  // the first time developer tools open: Chromium lets a page open a window only
  // during one. Web content never reaches this page.
  var openDockHeader: () => boolean;
  var openDockSplitter: () => boolean;
}

/** Window names the browser accepts for the dock's parts; `DOCK_*_NAME` in shell.rs. */
const DOCK_HEADER_NAME = "browser-dock-header";
const DOCK_SPLITTER_NAME = "browser-dock-splitter";

/** Opens the window `name` with `content` drawn into it; false if it did not open. */
function openPart(name: string, title: string, kind: string, content: (doc: Document) => JSX.Element): boolean {
  const win = window.open("", name);
  if (!win) return false;
  const doc = win.document;
  doc.documentElement.lang = document.documentElement.lang;
  doc.title = title;
  // The blank window inherits this page's Content-Security-Policy, which allows
  // exactly these style elements by hash; copies of them carry the same styles.
  for (const style of document.querySelectorAll("style")) doc.head.append(doc.importNode(style, true));
  // Solid listens for most events once per document; this is another document.
  delegateEvents([...DelegatedEvents], doc);
  doc.body.classList.add(kind);
  doc.addEventListener("contextmenu", (e) => e.preventDefault());
  render(() => content(doc), doc.body);
  return true;
}

/** Lets the browser open the dock's header and splitter, each once. */
export function mountDock() {
  let header = false;
  let splitter = false;
  globalThis.openDockHeader = () =>
    (header ||= openPart(DOCK_HEADER_NAME, "Developer tools", "dock-header-doc", (doc) => <DockHeader doc={doc} />));
  globalThis.openDockSplitter = () =>
    (splitter ||= openPart(DOCK_SPLITTER_NAME, "Developer tools splitter", "dock-splitter-doc", (doc) => (
      <DockSplitter doc={doc} />
    )));
}

function DockHeader(props: { doc: Document }) {
  createEffect(() => props.doc.body.classList.toggle("light", ui.light));
  const right = () => ui.settings.dockSide === "right";
  const moveLabel = () => (right() ? "Move developer tools below the page" : "Move developer tools beside the page");
  return (
    <div class="dock">
      <div class="dock-header">
        <span class="dock-title">
          <CodeIcon />
          Developer tools
        </span>
        {/* One tool for now; the dock is built to hold more. */}
        <div class="dock-tools" role="tablist" aria-label="Tools">
          <button class="dock-tool" role="tab" aria-selected="true" tabIndex={-1}>
            Inspector
          </button>
        </div>
        <div class="dock-actions">
          <button
            class="icon small"
            title={moveLabel()}
            aria-label={moveLabel()}
            onClick={() => send({ cmd: "set_dock_side", side: right() ? "bottom" : "right" })}
          >
            {right() ? <PanelBottomIcon /> : <PanelRightIcon />}
          </button>
          <button
            class="icon small"
            title="Close developer tools"
            aria-label="Close developer tools"
            onClick={() => send({ cmd: "close_dev_tools" })}
          >
            <CloseIcon size={14} />
          </button>
        </div>
      </div>
      <div class="dock-body" />
    </div>
  );
}

/**
 * The splitter: reports where it is dragged (screen coordinates; the browser keeps the
 * one across it). A double click puts it back where it starts.
 */
function DockSplitter(props: { doc: Document }) {
  createEffect(() => props.doc.body.classList.toggle("light", ui.light));
  const body = props.doc.body;
  let dragging = false;
  const end = () => {
    dragging = false;
    body.classList.remove("dragging");
  };
  body.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    dragging = true;
    body.classList.add("dragging");
    body.setPointerCapture(e.pointerId);
  });
  body.addEventListener("pointermove", (e) => {
    if (dragging) send({ cmd: "drag_dock", screen: [Math.round(e.screenX), Math.round(e.screenY)] });
  });
  body.addEventListener("pointerup", end);
  body.addEventListener("pointercancel", end);
  body.addEventListener("dblclick", () => send({ cmd: "drag_dock", screen: null }));
  return <div class="dock-grip" />;
}
