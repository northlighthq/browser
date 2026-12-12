// Sheets rise from the bottom of the sidebar (downloads, workspaces) and stay mounted
// while their closing animation runs. A sheet's header snaps it: dragged up, it becomes
// tall and is held open through clicks elsewhere; dragged down, a tall sheet goes back
// to its size and a sheet at its size closes.

import { createSignal, type JSX, Show } from "solid-js";
import { CloseIcon } from "../components/icons";
import { MOTION } from "../app/motion";

/** How long a sheet's closing animation runs, in ms; matches styles/sheets.css. */
export const SHEET_CLOSE_MS = MOTION.exit;

/**
 * How long the sidebar takes to change width, in ms: the browser's motion
 * (`developer::dock::SIDEBAR_MS`, the same step). The UI page cannot watch it:
 * its overlay clips the page, which keeps its own width.
 */
export const SIDEBAR_MOTION_MS = MOTION.sidebar;

/** A sheet that stays mounted while its closing animation runs. */
export function createSheet() {
  const [open, setOpen] = createSignal(false);
  const [mounted, setMounted] = createSignal(false);
  // Dragged up by its header: it stays open through clicks elsewhere until it is
  // dragged down or closed.
  const [held, setHeld] = createSignal(false);
  return {
    open,
    mounted,
    held,
    setHeld,
    show: () => {
      setMounted(true);
      setOpen(true);
    },
    hide: () => {
      if (!open()) return;
      setHeld(false);
      setOpen(false);
      setTimeout(() => {
        if (!open()) setMounted(false);
      }, SHEET_CLOSE_MS);
    },
  };
}

export type SheetState = ReturnType<typeof createSheet>;

/** How far a dragged sheet follows the pointer at most, in px. */
const SHEET_PULL = 48;

/**
 * Follows a drag on `el`'s header (see the top of this file). The sheet follows the
 * pointer with growing resistance meanwhile, and springs back when released.
 */
function resizeSheet(e: PointerEvent, owner: SheetState, el: HTMLElement | undefined) {
  if (e.button !== 0 || (e.target as Element).closest("button") || !el) return;
  const sheet = el;
  const start = e.clientY;
  sheet.classList.add("resizing");
  const move = (m: PointerEvent) => {
    const d = start - m.clientY;
    const pull = Math.sign(d) * SHEET_PULL * (1 - Math.exp(-Math.abs(d) / 90));
    sheet.style.setProperty("translate", `0 ${-pull}px`);
  };
  const up = (u: PointerEvent) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    sheet.classList.remove("resizing");
    sheet.style.removeProperty("translate");
    const moved = start - u.clientY;
    if (moved > 24) {
      sheet.classList.add("tall");
      owner.setHeld(true);
    } else if (moved < -24) {
      if (sheet.classList.contains("tall")) {
        sheet.classList.remove("tall");
        owner.setHeld(false);
      } else {
        owner.hide();
      }
    }
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
}

/**
 * A sheet while `sheet` is mounted: a header with a grabber, `title`, `actions` and a
 * close button, then `children`. `ref` receives the sheet's element.
 */
export function Sheet(props: {
  sheet: SheetState;
  class: string;
  title: string;
  closeLabel: string;
  ref: (el: HTMLElement) => void;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  let section: HTMLElement | undefined;
  return (
    <Show when={props.sheet.mounted()}>
      <section
        ref={(el) => {
          section = el;
          props.ref(el);
        }}
        class={`sheet ${props.class}`}
        classList={{ closing: !props.sheet.open() }}
        aria-label={props.title}
      >
        <header class="sheet-header resizable" title="Drag up to keep it open, down to close it" onPointerDown={(e) => resizeSheet(e, props.sheet, section)}>
          <span class="grabber" aria-hidden="true" />
          <span class="sheet-title">{props.title}</span>
          {props.actions}
          <button class="icon small" title="Close" aria-label={props.closeLabel} onClick={props.sheet.hide}>
            <CloseIcon size={12} />
          </button>
        </header>
        {props.children}
      </section>
    </Show>
  );
}
