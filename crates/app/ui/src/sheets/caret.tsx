// F7's question before caret browsing is turned on (`caret.rs`), as Chromium asks it:
// a stray F7 would otherwise change what the arrow keys do in every page. It takes the
// keyboard, Escape or Cancel leaves caret browsing off, and either answer gives the
// page the focus back.

import { createEffect, createRoot, createSignal, on, onMount } from "solid-js";
import { send } from "../app/bridge";
import { focusPage } from "../app/focus";
import { setStatus, ui } from "../app/store";
import { KeyboardIcon } from "../components/icons";
import { NoticeActions, NoticeCard, NoticeHead, NoticeText } from "../notices/card";

const [asked, setAsked] = createSignal(false);

/** The question is shown; it takes the page's place among the notices. */
export const caretAsked = asked;

/** The browser asks: F7 was pressed with caret browsing off. */
export const askCaretBrowsing = () => setAsked(true);

// The status line says when caret browsing changes (it is polite to screen readers),
// for a few seconds: nothing else on screen shows it.
createRoot(() =>
  createEffect(
    on(
      () => ui.settings.caretBrowsing,
      (on) => {
        const text = on ? "Caret browsing on: F7 turns it off" : "Caret browsing off";
        setStatus(text);
        setTimeout(() => {
          if (ui.settings.caretBrowsing === on) setStatus((now) => (now === text ? "" : now));
        }, 4000);
      },
      { defer: true },
    ),
  ),
);

export function CaretQuestion() {
  const [dontAsk, setDontAsk] = createSignal(false);
  let turnOn!: HTMLButtonElement;
  // The main answer takes the keyboard, so Enter turns it on and Escape cancels.
  onMount(() => queueMicrotask(() => turnOn.focus({ preventScroll: true })));
  const answer = (on: boolean) => {
    if (on && dontAsk()) send({ cmd: "set_caret_browsing_ask", ask: false });
    if (on) send({ cmd: "set_caret_browsing", on: true });
    setAsked(false);
    setDontAsk(false);
    focusPage();
  };
  return (
    <div class="notice-frame">
      <NoticeCard class="caret-question" tone="accent" role="alertdialog" label="Turn on caret browsing?" onEscape={() => answer(false)}>
        <NoticeHead icon={<KeyboardIcon />} tone="accent" title="Turn on caret browsing?" sub="F7" onClose={() => answer(false)} closeLabel="Cancel" />
        <NoticeText>
          A caret shows in the text of pages: the arrow keys move it, and with Shift they select. Press F7 again to turn it off.
        </NoticeText>
        <label class="notice-remember">
          <span>Do not ask again</span>
          <input type="checkbox" class="switch-input" checked={dontAsk()} onChange={(e) => setDontAsk(e.currentTarget.checked)} />
        </label>
        <NoticeActions>
          <button class="button" onClick={() => answer(false)}>
            Cancel
          </button>
          <button ref={turnOn} class="button primary" onClick={() => answer(true)}>
            Turn on
          </button>
        </NoticeActions>
      </NoticeCard>
    </div>
  );
}
