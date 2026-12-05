// The notice that "Clear" closed this window's unpinned tabs, with an Undo that reopens
// them. The browser decides when it shows and takes it away.

import { Show } from "solid-js";
import type { UiClearNotice } from "../bindings/UiClearNotice";
import { send } from "../app/bridge";

export function ClearNotice(props: { notice: UiClearNotice }) {
  const text = () => (props.notice.count === 1 ? "Closed 1 tab" : `Closed ${props.notice.count} tabs`);
  return (
    <div class="skip-notice clear-notice" role="status" title={text()}>
      <span class="skip-notice-text">{text()}</span>
      <Show when={props.notice.undoable}>
        <button class="button small" onClick={() => send({ cmd: "undo_clear", notice: props.notice.id })}>
          Undo
        </button>
      </Show>
    </div>
  );
}
