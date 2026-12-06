// Startup, a section of General (general.tsx): whether the open tabs are kept between
// runs (sealed to the saved passwords' keyring), the tabs earlier runs left, and how the
// last run ended.

import { Show } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { RestoreMode } from "../bindings/RestoreMode";
import type { SettingsSection } from "./registry";

/** Whether the tabs are kept now, or why they are not. */
function SessionStatus() {
  const restore = () => ui.sessionRestore;
  const text = () => {
    const r = restore();
    if (r.mode === "never") return "Open tabs are not kept.";
    if (r.problem) return r.problem;
    if (r.saved) return "Open tabs are kept, encrypted with your saved passwords' keyring. Private tabs and protected containers' tabs are never kept here.";
    return "Open tabs are kept, encrypted, once there are tabs to keep.";
  };
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Open tabs</span>
        <span class="setting-note">{text()}</span>
        <Show when={restore().leftOut > 0}>
          <span class="setting-note">
            {restore().leftOut === 1 ? "1 tab is" : `${restore().leftOut} tabs are`} left out: too many tabs, or too long an
            address.
          </span>
        </Show>
        <Show when={restore().unclean}>
          <span class="setting-note">The browser did not close properly last time.</span>
        </Show>
      </span>
    </div>
  );
}

/** The tabs of earlier runs, while they wait (also after "Not now"). */
function WaitingTabs() {
  return (
    <Show when={ui.sessionRestore.offer}>
      {(offer) => (
        <div class="setting">
          <span class="setting-text">
            <span class="setting-label">Tabs from last time</span>
            <span class="setting-note">
              {offer().sessions === 1 ? "Saved by the last run." : `Saved by ${offer().sessions} runs.`}
              {offer().locked ? " Restoring asks to unlock saved passwords." : ""}
            </span>
            <Show when={offer().error}>{(error) => <span class="setting-note">{error()}</span>}</Show>
          </span>
          <button class="button" disabled={offer().answering} onClick={() => send({ cmd: "restore_session", answer: "discard" })}>
            Discard
          </button>
          <button class="button primary" disabled={offer().answering} onClick={() => send({ cmd: "restore_session", answer: "restore" })}>
            Restore
          </button>
        </div>
      )}
    </Show>
  );
}

/** Which tabs come back when the browser starts. */
export const startupSection = (): SettingsSection => ({
  title: "Startup",
  items: [
    {
      kind: "choice",
      id: "restore-session",
      label: "Restore tabs",
      note: "Which tabs come back when the browser starts",
      layout: "list",
      options: [
        { value: "every_start", label: "At every start", note: "The tabs open when the browser closed are offered again" },
        { value: "after_crash", label: "After a crash only", note: "Kept only until the browser closes properly" },
        {
          value: "never",
          label: "Never",
          note: "Nothing is kept, and what was kept is removed",
          confirm: "Stop keeping tabs? The tabs kept from earlier runs are removed now.",
        },
      ],
      value: () => ui.sessionRestore.mode,
      default: () => ui.defaults?.restoreSession,
      set: (mode) => send({ cmd: "set_restore_mode", mode: mode as RestoreMode }),
    },
    {
      kind: "custom",
      id: "session-status",
      label: "Open tabs",
      keywords: "kept encrypted keyring session",
      render: () => <SessionStatus />,
    },
    {
      kind: "custom",
      id: "waiting-tabs",
      label: "Tabs from last time",
      keywords: "restore discard session",
      render: () => <WaitingTabs />,
    },
  ],
});
