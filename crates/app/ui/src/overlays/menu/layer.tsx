// The open menu, drawn on the surface over the window.

import { createEffect, Show, untrack } from "solid-js";
import { unwrap } from "solid-js/store";
import { ui } from "../../app/store";
import { current, endSurface } from "../../layout/surface";
import { topBarDoc } from "../../layout/topbar";
import { closedHere, closing, dismiss, fieldTarget, finish, fromKeyboard, markInvoker, markOpened, openSubs, panels, setClosing, setPlaced, setShown, shown } from "./state";
import { Measure, Panel } from "./panel";

/** How long a text field's document may lose the focus to the menu before the menu
 * counts it as lost, in ms: the focus reaches the surface's document a little after it
 * leaves the field's. */
const BLUR_GRACE_MS = 60;

/**
 * The open menu, drawn on the surface over the window; mounted once in the surface's
 * document. `opener` is the UI page's document and `topBar` the top bar's, which keep
 * the keyboard for a text field's menu.
 */
export function MenuLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window;
  createEffect(() => {
    const menu = ui.menu;
    const current = untrack(shown);
    if (menu && !menu.native && menu.token !== closedHere) {
      if (current?.token !== menu.token) {
        if (current) endSurface(current.token, false);
        setClosing(false);
        setPlaced(new Map());
        openSubs.clear();
        markOpened();
        setShown(structuredClone(unwrap(menu)));
      }
    } else if (current && !untrack(closing) && menu?.token !== current.token) {
      // Closed by the browser (the target went away, or another menu opened natively).
      finish(false);
    }
    // Mark what the menu (drawn here or natively) belongs to while it is open.
    markInvoker(!!menu);
  });

  const onKey = (e: KeyboardEvent) => {
    const panel = panels[panels.length - 1];
    if (!untrack(shown) || untrack(closing) || !panel) return;
    if (panel.key(e)) {
      e.preventDefault();
      e.stopPropagation();
    }
  };
  // A press on the surface outside the panels closes the menu; the press is not passed
  // on to what the surface covers.
  const onPointerDown = (e: PointerEvent) => {
    if (!((e.target as Element | null)?.closest?.(".menu"))) dismiss(fieldTarget);
  };
  const onBlur = () => {
    if (!fieldTarget) dismiss();
  };
  const onWheel = (e: WheelEvent) => {
    if (!((e.target as Element | null)?.closest?.(".menu"))) dismiss(fieldTarget);
  };
  // The menu of a text field leaves the keyboard in the field's document; it closes
  // when that document loses the focus to anything but the menu.
  const onOpenerBlur = () => {
    if (!fieldTarget || !untrack(shown)) return;
    setTimeout(() => {
      if (!doc.hasFocus()) dismiss();
    }, BLUR_GRACE_MS);
  };
  const onOpenerScroll = () => untrack(shown) && dismiss();
  const openers = () => [document, topBarDoc()].filter((d): d is Document => d !== null);
  doc.addEventListener("keydown", onKey, true);
  doc.addEventListener("pointerdown", onPointerDown, true);
  doc.addEventListener("wheel", onWheel, { capture: true, passive: true });
  win.addEventListener("blur", onBlur);
  const listening = new Set<Document>();
  createEffect(() => {
    for (const d of openers()) {
      if (listening.has(d)) continue;
      listening.add(d);
      d.addEventListener("keydown", onKey, true);
      d.addEventListener("scroll", onOpenerScroll, true);
      d.defaultView?.addEventListener("blur", onOpenerBlur);
    }
  });

  return (
    <div class="menu-layer">
      <Show when={shown()} keyed>
        {(menu) => (
          <>
            <Measure menu={menu} />
            <Show when={current()?.token === menu.token}>
              <Panel
                items={menu.items}
                path={[]}
                token={menu.token}
                label={`${menu.context.replaceAll("_", " ")} menu`}
                activateFirst={fromKeyboard}
                onBack={() => dismiss(true)}
              />
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

