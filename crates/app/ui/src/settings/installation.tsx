// The installation beside the update check (Settings, Privacy, "Connections the
// browser makes"): the update mode of a copy installed from the AppImage, the
// root-owned updater's last check, "Update now", "Check now" and uninstalling; what
// happens to the updates of a package manager's installation. Every change asks for the administrator's password.

import { For, Show } from "solid-js";
import type { UpdateMode } from "../bindings/UpdateMode";
import type { InstallAction } from "../bindings/InstallAction";
import { send } from "../app/bridge";
import { ui } from "../app/store";

/** Sends an installation step to the browser. */
export const installation = (action: InstallAction) => send({ cmd: "installation", action });

/** The update modes, in the order the install card and Settings offer them. */
export const UPDATE_MODES: { mode: UpdateMode; label: string; note: string }[] = [
  {
    mode: "silent",
    label: "Silent",
    note: "New releases are installed without asking, by a daily system task; restart the browser to use them",
  },
  {
    mode: "ask",
    label: "Download and ask",
    note: "The browser tells you about a new release and installs it when you click Update now",
  },
  { mode: "notify", label: "Notify only", note: "The browser only tells you about a new release" },
];

/** A choice of update mode: radio buttons with a note under each. */
export function ModeChoice(props: { name: string; mode: UpdateMode; disabled?: boolean; onChange: (mode: UpdateMode) => void }) {
  return (
    <div class="update-modes" role="radiogroup" aria-label="How updates are installed">
      <For each={UPDATE_MODES}>
        {(m) => (
          <label class="update-mode">
            <input
              type="radio"
              name={props.name}
              value={m.mode}
              checked={props.mode === m.mode}
              disabled={props.disabled}
              onChange={(e) => {
                props.onChange(m.mode);
                // The buttons show the mode in effect: Settings changes it only once the
                // administrator's password was given, and a refusal leaves it as it was.
                for (const r of e.currentTarget.closest(".update-modes")?.querySelectorAll("input") ?? []) {
                  r.checked = r.value === props.mode;
                }
              }}
            />
            <span class="setting-text">
              <span class="setting-label">{m.label}</span>
              <span class="setting-note">{m.note}</span>
            </span>
          </label>
        )}
      </For>
    </div>
  );
}

/** The installation's state and what can be done about it. */
export function InstallationStatus() {
  const i = () => ui.settings.installation;
  const u = () => ui.settings.updates;
  const busy = () => i().busy !== null;
  return (
    <>
      <Show when={i().managed}>
        <div class="setting installation-mode">
          <span class="setting-text">
            <span class="setting-label">Updates of this installation</span>
            <span class="setting-note">
              Installed {i().installedVersion}
              {i().newest ? `; newest release ${i().newest}` : ""}. Changing this asks for the administrator's password.
            </span>
          </span>
        </div>
        <ModeChoice
          name="installation-mode"
          mode={i().mode ?? "silent"}
          disabled={busy()}
          onChange={(mode) => installation({ do: "set_mode", mode })}
        />
      </Show>
      <Show when={i().packageManager}>
        {(text) => (
          <div class="setting installation-package">
            <span class="setting-text">
              <span class="setting-note">{text()}</span>
            </span>
          </div>
        )}
      </Show>
      <div class="setting-row installation-actions">
        <button
          class="button"
          disabled={busy() || !u().available || !u().enabled}
          title={u().available ? "Asks for the list of releases now" : (u().off ?? "")}
          onClick={() => installation({ do: "check_now" })}
        >
          Check now
        </button>
        <Show when={i().managed}>
          <button class="button primary" disabled={busy() || !i().updateAvailable} onClick={() => installation({ do: "update_now" })}>
            Update now
          </button>
          <button class="button danger" disabled={busy()} onClick={() => installation({ do: "uninstall" })}>
            Uninstall
          </button>
        </Show>
        <Show when={i().canInstall}>
          <button class="button primary" disabled={busy()} onClick={() => installation({ do: "install", mode: "silent" })}>
            Install
          </button>
        </Show>
      </div>
      <Show when={i().busy}>{(what) => <span class="setting-note installation-busy">{what()}…</span>}</Show>
      <Show when={i().result}>
        {(result) => (
          <div class="setting-row installation-result">
            <span classList={{ "setting-error": i().failed, "setting-note": !i().failed }}>{result()}</span>
            <button class="button" onClick={() => installation({ do: "dismiss" })}>
              OK
            </button>
          </div>
        )}
      </Show>
      <Show when={i().error}>{(error) => <span class="setting-error installation-error">The updater: {error()}</span>}</Show>
    </>
  );
}
