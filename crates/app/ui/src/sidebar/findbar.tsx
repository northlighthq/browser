// The find bar in the sidebar: searches the active page as the user types.

import { createEffect, on } from "solid-js";
import { send } from "../app/bridge";
import { findStep, focusFind, focusPage, setFindOpen } from "../app/focus";
import { ChevronDownIcon, ChevronUpIcon, CloseIcon } from "../components/icons";
import { ui } from "../app/store";

export function FindBar() {
  let input!: HTMLInputElement;
  const close = () => {
    setFindOpen(false);
    send({ cmd: "stop_find" });
  };
  const find = (forward: boolean, next: boolean) => send({ cmd: "find", text: input.value, forward, next });

  createEffect(on(findStep, (step) => step && input.value && find(step.forward, true), { defer: true }));

  createEffect(() => {
    if (focusFind() === 0) return;
    queueMicrotask(() => {
      input.focus();
      input.select();
    });
  });

  return (
    <div class="find" role="search">
      <input
        ref={input}
        type="text"
        spellcheck={false}
        autocomplete="off"
        placeholder="Find in page"
        aria-label="Find in page"
        onInput={() => find(true, false)}
        onKeyDown={(e) => {
          if (e.key === "Enter") find(!e.shiftKey, true);
          else if (e.key === "Escape") {
            close();
            focusPage();
          }
        }}
      />
      <span class="find-count" aria-live="polite">
        {ui.find ? `${ui.find.current}/${ui.find.count}` : ""}
      </span>
      <button class="icon small" title="Previous match (Shift+Enter)" aria-label="Previous match" onClick={() => find(false, true)}>
        <ChevronUpIcon />
      </button>
      <button class="icon small" title="Next match (Enter)" aria-label="Next match" onClick={() => find(true, true)}>
        <ChevronDownIcon />
      </button>
      <button class="icon small" title="Close (Esc)" aria-label="Close find bar" onClick={close}>
        <CloseIcon size={12} />
      </button>
    </div>
  );
}
