// A plugin's modal (components, section 6.1), drawn on the surface over the window like
// the site cards: the browser sends its resolved tree and width, this page draws it out
// of sight and reports its height, and the browser centres it. The frame names the
// plugin and has a close button the plugin cannot remove. Escape, the close button, a
// click outside it and the focus leaving it close it; the plugin is told.

import { createEffect, createSignal, onCleanup, Show, untrack } from "solid-js";
import type { UiPluginModal } from "../bindings/UiPluginModal";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { CloseIcon, PuzzleIcon } from "../components/icons";
import { current, endSurface, layoutSize, placePanel, visible } from "../layout/surface";
import { PluginTree } from "./render";
import { MOTION } from "../app/motion";

declare global {
  // The open modal, read by the end-to-end tests through DevTools.
  var pluginModal: UiPluginModal | undefined;
}

/** How long the closing animation runs, in ms; matches styles/plugins.css. */
const CLOSE_MS = MOTION.fast;

const [modal, setModal] = createSignal<UiPluginModal | null>(null);
const [closing, setClosing] = createSignal(false);

export function onPluginModal(message: UiPluginModal) {
  globalThis.pluginModal = message;
  setClosing(false);
  setModal(message);
}

/** The browser closed the modal (the plugin did, or it stopped). */
export function onPluginModalClosed(token: number) {
  if (untrack(modal)?.token === token) finish();
}

function finish() {
  const open = untrack(modal);
  if (!open || untrack(closing)) return;
  setClosing(true);
  setTimeout(() => {
    if (untrack(modal)?.token === open.token) {
      setModal(null);
      globalThis.pluginModal = undefined;
      endSurface(open.token, true);
    }
  }, CLOSE_MS);
}

function dismiss(refocus: boolean) {
  const open = untrack(modal);
  if (!open || untrack(closing)) return;
  finish();
  send({ cmd: "close_plugin_modal", token: open.token, refocus });
}

/** The modal layer, mounted once in the surface's document. */
export function PluginModalLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window & typeof globalThis;
  let el: HTMLDivElement | undefined;

  // The state no longer names it: closed by the browser.
  createEffect(() => {
    const open = modal();
    if (open && ui.pluginWidgets.modal !== open.token && !untrack(closing) && untrack(current)?.token === open.token) finish();
  });

  const measure = () => {
    const open = untrack(modal);
    if (!el || !open || untrack(closing)) return;
    send({ cmd: "layout_plugin_modal", token: open.token, height: layoutSize(el)[1] });
  };
  createEffect(() => {
    const open = modal();
    if (!open || !el) return;
    el.style.setProperty("--modal-width", `${open.width}px`);
    el.style.setProperty("--modal-max-height", `${open.maxHeight}px`);
    queueMicrotask(measure);
  });
  createEffect(() => {
    const use = current();
    const open = modal();
    if (el && use && open && use.token === open.token) placePanel(el, use);
  });
  createEffect(() => {
    if (visible() && modal() && current()?.token === modal()?.token) el?.focus({ preventScroll: true });
  });

  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && untrack(modal)) {
      e.preventDefault();
      e.stopPropagation();
      dismiss(true);
    }
  };
  const onPointerDown = (e: PointerEvent) => {
    if (untrack(modal) && !(e.target as Element | null)?.closest?.(".plugin-modal")) dismiss(false);
  };
  const onBlur = () => {
    if (untrack(modal) && untrack(current)?.token === untrack(modal)?.token) dismiss(false);
  };
  doc.addEventListener("keydown", onKey, true);
  doc.addEventListener("pointerdown", onPointerDown, true);
  win.addEventListener("blur", onBlur);
  onCleanup(() => {
    doc.removeEventListener("keydown", onKey, true);
    doc.removeEventListener("pointerdown", onPointerDown, true);
    win.removeEventListener("blur", onBlur);
  });

  return (
    <Show when={modal()} keyed>
      {(open) => (
        <div
          ref={el}
          class="plugin-modal"
          classList={{ placed: current()?.token === open.token, closing: closing() }}
          role="dialog"
          tabindex="-1"
          aria-label={`${open.pluginName} asks`}
          data-plugin={open.plugin}
          data-modal-token={open.token}
        >
          <header class="plugin-frame-head plugin-modal-head">
            <span class="plugin-frame-mark" aria-hidden="true">
              <PuzzleIcon size={12} />
            </span>
            <span class="plugin-frame-name">{open.pluginName}</span>
            <Show when={open.development}>
              <span class="plugin-frame-dev">development</span>
            </Show>
            <button class="icon plugin-modal-close" title="Close" aria-label="Close" onClick={() => dismiss(true)}>
              <CloseIcon size={11} />
            </button>
          </header>
          <div class="plugin-body plugin-modal-body">
            <PluginTree
              tree={open.tree}
              act={(key, value) => send({ cmd: "plugin_action", instance_key: null, modal: open.token, key, value })}
              owner={open.pluginName}
              waiting=""
            />
          </div>
        </div>
      )}
    </Show>
  );
}
