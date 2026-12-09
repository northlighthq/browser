// Import & backups › Back up & restore and › Snapshots: exporting the profile's state
// to an encrypted file, restoring one at the next start, and the profile's local
// snapshots with what the check at start found (docs/adr/0049-profile-backups.md). The
// browser does the work; these pages send what the user typed and show what the
// browser reports in `ui.backups`. Import from another browser is import.tsx.

import { createSignal, For, Show } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { BackupAction } from "../bindings/BackupAction";
import type { BackupSummary } from "../bindings/BackupSummary";
import type { UiBackupCode } from "../bindings/UiBackupCode";
import { CheckIcon, RestoreIcon, WarningIcon } from "../components/icons";
import { BOOKMARK_FILE_SECTION, IMPORT_SECTION } from "./import";
import { ChoiceList } from "./items";
import { registerBrowserPage, type SettingsSection } from "./registry";
import { Steps } from "./steps";

/** The flow the user acted in last, where the browser's next error is shown. */
const [lastFlow, setLastFlow] = createSignal<"export" | "restore">("export");

const run = (action: BackupAction) => {
  if (action.do === "export" || action.do === "copy_code" || action.do === "dismiss_code") setLastFlow("export");
  else setLastFlow("restore");
  send({ cmd: "backups", action });
};
const b = () => ui.backups;

// The last export's recovery code: it comes in a message of its own, never in the state.
const [recoveryCode, setRecoveryCode] = createSignal<string | null>(null);

/** The browser sends the code after an export, and null once it is gone. */
export function onBackupCode(message: UiBackupCode) {
  setRecoveryCode(message.code);
}

/** The browser's last error, under the flow the user acted in. */
function FlowError(props: { flow: "export" | "restore" }) {
  return (
    <Show when={lastFlow() === props.flow && b()?.error}>
      {(error) => (
        <p class="flow-problem backups-error" role="alert">
          {error()}
        </p>
      )}
    </Show>
  );
}

function ExportForm() {
  const [mode, setMode] = createSignal<"code" | "passphrase">("code");
  const [problem, setProblem] = createSignal("");
  let first!: HTMLInputElement;
  let second!: HTMLInputElement;
  const min = () => b()?.minPassphrase ?? 12;
  return (
    <form
      class="flow backups-export"
      aria-label="Export a backup"
      onSubmit={(e) => {
        e.preventDefault();
        setProblem("");
        if (mode() === "code") return run({ do: "export" });
        if ([...first.value].length < min()) return setProblem(`The passphrase needs at least ${min()} characters.`);
        if (first.value !== second.value) return setProblem("The two passphrases differ.");
        run({ do: "export", passphrase: first.value });
        first.value = "";
        second.value = "";
      }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <div class="flow-head">
        <span class="setting-text">
          <span class="setting-label">Export a backup</span>
          <span class="setting-note">
            One encrypted file in your download folder with your settings, bookmarks, workspaces, containers, site
            permissions, plugins, keyrings and saved passwords. History and open tabs are never in it; saved passwords stay
            locked by their keyrings inside it
          </span>
        </span>
      </div>
      <p class="flow-label">Protect it with</p>
      <ChoiceList
        label="How the backup is protected"
        options={[
          { value: "code", label: "A new recovery code", note: "Shown once, after the export; the strongest protection" },
          { value: "passphrase", label: "A passphrase", note: `One you choose, at least ${min()} characters` },
        ]}
        value={mode()}
        set={(value) => setMode(value as "code" | "passphrase")}
      />
      <Show when={mode() === "passphrase"}>
        <div class="flow-fields">
          <label class="engine-field">
            <span>Passphrase</span>
            <input ref={first} name="backup_passphrase" type="password" autocomplete="off" />
          </label>
          <label class="engine-field">
            <span>Passphrase again</span>
            <input ref={second} name="backup_passphrase_again" type="password" autocomplete="off" />
          </label>
        </div>
      </Show>
      <Show when={problem()}>
        <p class="flow-problem" role="alert">
          {problem()}
        </p>
      </Show>
      <FlowError flow="export" />
      <div class="flow-footer">
        <span class="setting-note">Old backups keep working with the passphrase or code they were made with.</span>
        <button type="submit" class="button primary" id="backup-export" disabled={!!b()?.busy}>
          {b()?.busy === "export" ? "Exporting…" : "Export"}
        </button>
      </div>
      <Show when={b()?.exported}>
        {(path) => (
          <div class="flow-result backups-exported" role="status">
            <CheckIcon />
            <span class="setting-text">
              <span class="setting-label">Backup written</span>
              <span class="setting-note">
                <code>{path()}</code>
              </span>
            </span>
          </div>
        )}
      </Show>
      <For each={b()?.leftOut ?? []}>{(text) => <p class="flow-problem backups-left-out">Left out: {text}</p>}</For>
      <Show when={recoveryCode()}>
        {(code) => (
          <div class="backups-code" role="status">
            <p class="setting-note">
              The backup's recovery code. Write it down: it is shown only now, and without it the backup cannot be opened. A copy is cleared from the clipboard in 30 seconds, but a clipboard manager may keep its own.
            </p>
            <p class="backups-code-text">
              <code>{code()}</code>
            </p>
            <div class="flow-actions">
              <button type="button" class="button" onClick={() => run({ do: "copy_code" })}>
                Copy
              </button>
              <button type="button" class="button primary" onClick={() => run({ do: "dismiss_code" })}>
                I wrote it down
              </button>
            </div>
          </div>
        )}
      </Show>
    </form>
  );
}

function SummaryList(props: { summary: BackupSummary }) {
  const s = () => props.summary;
  const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
  return (
    <ul class="flow-list backups-summary">
      <li>
        Made {s().created} by version {s().browser}
      </li>
      <li>
        {count(s().bookmarks, "bookmark", "bookmarks")}, {count(s().workspaces, "workspace", "workspaces")},{" "}
        {count(s().searchEngines, "search engine", "search engines")}
      </li>
      <li>
        {count(s().containers, "container", "containers")} ({s().protectedContainers} protected,{" "}
        {count(s().sealedFiles, "sealed file", "sealed files")})
      </li>
      <li>{count(s().sitePermissions, "remembered site permission", "remembered site permissions")}</li>
      <li>
        {count(s().keyrings, "keyring", "keyrings")}, {count(s().loginStores, "file of saved passwords", "files of saved passwords")}
      </li>
      <li>{s().plugins.length ? `Plugins: ${s().plugins.join(", ")}` : "No plugin"}</li>
    </ul>
  );
}

const RESTORE_STEPS = ["Choose a file", "Unlock it", "Confirm"] as const;

/** Where restoring is: choosing a file, unlocking it, or confirming (and staged). */
const restoreStep = () => (b()?.checked || b()?.staged ? 2 : b()?.chosen ? 1 : 0);

function RestoreForm() {
  let secret!: HTMLInputElement;
  return (
    <form
      class="flow backups-import"
      aria-label="Restore a backup"
      onSubmit={(e) => {
        e.preventDefault();
        run({ do: "check", secret: secret.value });
        secret.value = "";
      }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <div class="flow-head">
        <span class="setting-text">
          <span class="setting-label">Restore a backup</span>
          <span class="setting-note">Replaces this profile's data with a backup's when the browser starts again; nothing changes until you confirm</span>
        </span>
      </div>
      <Steps label="Restoring a backup" steps={RESTORE_STEPS} at={restoreStep()} busy={b()?.busy === "check"} />
      <Show
        when={!b()?.staged}
        fallback={
          <>
            <div class="flow-result backups-staged" role="status">
              <RestoreIcon />
              <span class="setting-text">
                <span class="setting-label">Ready to restore</span>
                <span class="setting-note">The backup is restored when the browser starts again. Quit and start it to finish</span>
              </span>
            </div>
            <div class="flow-footer">
              <span />
              <button type="button" class="button" id="backup-cancel" onClick={() => run({ do: "cancel" })}>
                Cancel the restore
              </button>
            </div>
          </>
        }
      >
        <div class="flow-file">
          <span class="setting-note">{b()?.chosen ? b()?.chosen : "No file chosen"}</span>
          <button type="button" class="button" classList={{ primary: !b()?.chosen }} id="backup-choose" onClick={() => run({ do: "choose" })}>
            {b()?.chosen ? "Choose another…" : "Choose a file…"}
          </button>
        </div>
        <Show when={b()?.chosen && !b()?.checked}>
          <label class="engine-field">
            <span>Passphrase or recovery code</span>
            <input ref={secret} name="backup_secret" type="password" autocomplete="off" />
          </label>
          <FlowError flow="restore" />
          <div class="flow-footer">
            <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
              Cancel
            </button>
            <button type="submit" class="button primary" id="backup-open" disabled={!!b()?.busy}>
              {b()?.busy === "check" ? "Opening…" : "Open"}
            </button>
          </div>
        </Show>
        <Show when={!b()?.chosen}>
          <FlowError flow="restore" />
        </Show>
        <Show when={b()?.checked}>
          {(summary) => (
            <>
              <p class="flow-label">In this backup</p>
              <SummaryList summary={summary()} />
              <p class="setting-note backups-replaces">
                It replaces this profile's settings, bookmarks, workspaces, containers, site permissions, plugins, keyrings and
                saved passwords when the browser starts again. What is there now, and the cookies and site data of this profile's
                containers, is moved to the backups folder of the profile, not deleted. Keyrings open with their passwords,
                recovery codes or security keys; a TPM of another computer does not open them here.
              </p>
              <FlowError flow="restore" />
              <div class="flow-footer">
                <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
                  Cancel
                </button>
                <button type="button" class="button danger" id="backup-confirm" disabled={!!b()?.busy} onClick={() => run({ do: "confirm" })}>
                  Restore at the next start
                </button>
              </div>
            </>
          )}
        </Show>
      </Show>
    </form>
  );
}

function Snapshots() {
  return (
    <div class="flow backups-snapshots">
      <For each={b()?.atStart ?? []}>
        {(text) => (
          <div class="flow-result warning backups-at-start" role="status">
            <WarningIcon />
            <span class="setting-note">{text}</span>
          </div>
        )}
      </For>
      <Show
        when={(b()?.snapshots.length ?? 0) > 0}
        fallback={<p class="flow-empty backups-snapshot-list">No snapshot yet: the first is taken when the browser starts.</p>}
      >
        <ul class="flow-list snapshots backups-snapshot-list" aria-label="Snapshots, newest first">
          <For each={b()?.snapshots ?? []}>
            {(time, i) => (
              <li>
                <span>{time}</span>
                <Show when={i() === 0}>
                  <span class="setting-default">Newest</span>
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

// Read no state: the settings view draws a page's items again whenever what its
// `sections` read changes, which would empty a passphrase being typed.
const BACKUP_SECTIONS: SettingsSection[] = [
  {
    title: "To a file",
    items: [
      {
        kind: "custom",
        id: "export",
        label: "Export a backup",
        keywords: "backup export encrypted recovery code passphrase file move computer",
        render: () => <ExportForm />,
      },
    ],
  },
  {
    title: "From a file",
    items: [
      {
        kind: "custom",
        id: "restore",
        label: "Restore a backup",
        keywords: "backup import restore open file recovery code passphrase",
        render: () => <RestoreForm />,
      },
    ],
  },
];

const SNAPSHOT_SECTIONS: SettingsSection[] = [
  {
    title: "Automatic snapshots",
    items: [
      {
        kind: "custom",
        id: "snapshots",
        label: "Automatic snapshots",
        keywords: "snapshots restore damaged copy backup",
        render: () => <Snapshots />,
      },
    ],
    footer:
      "At each start the browser copies your settings, bookmarks, workspaces, site permissions and plugins' settings if they " +
      "changed, and restores a damaged file from the newest copy. Saved passwords are not copied.",
  },
];

registerBrowserPage("import", {
  description: "Bring bookmarks, passwords, open tabs and cookies from another browser on this computer.",
  sections: () => [IMPORT_SECTION, BOOKMARK_FILE_SECTION],
});

registerBrowserPage("backups", {
  description: "Move this profile to another computer, or keep a copy of it, in one encrypted file.",
  sections: () => BACKUP_SECTIONS,
});

registerBrowserPage("snapshots", {
  description: "Copies the browser keeps by itself, to repair a damaged profile.",
  sections: () => SNAPSHOT_SECTIONS,
});
