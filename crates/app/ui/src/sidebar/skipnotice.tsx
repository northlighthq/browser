// The notice that a SponsorBlock segment was skipped in the active tab, with an Undo
// that plays it after all. The browser decides when it shows and takes it away; the
// page never sees it.

import type { UiSkipNotice } from "../bindings/UiSkipNotice";
import { send } from "../app/bridge";

/** "1:05" or "1:02:05" for a time in seconds. */
function clock(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

export function SkipNotice(props: { notice: UiSkipNotice }) {
  const text = () => `Skipped ${props.notice.label}, ${clock(props.notice.from)} to ${clock(props.notice.to)}`;
  return (
    <div class="skip-notice" role="status" title={text()}>
      <span class="skip-notice-text">{text()}</span>
      <button class="button small" onClick={() => send({ cmd: "undo_skip", notice: props.notice.id })}>
        Undo
      </button>
    </div>
  );
}
