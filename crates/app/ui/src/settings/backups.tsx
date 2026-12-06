// Backups: the profile's local snapshots and what the check at start found, exporting
// the profile's state to an encrypted file, and importing one at the next start
// (docs/adr/0049-profile-backups.md). The browser does the work; this page sends what
// the user typed and shows what the browser reports in `ui.backups`.

import { createSignal, For, Show } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { BackupAction } from "../bindings/BackupAction";
import type { BackupSummary } from "../bindings/BackupSummary";
import type { UiBackupCode } from "../bindings/UiBackupCode";
import { FileIcon } from "../components/icons";
import { IMPORT_SECTION } from "./import";
import { ChoiceList } from "./items";
import { registerCategory, type SettingsSection } from "./registry";

const run = (action: BackupAction) => send({ cmd: "backups", action });
const b = () => ui.backups;

// The last export's recovery code: it comes in a message of its own, never in the state.
const [recoveryCode, setRecoveryCode] = createSignal<string | null>(null);

/** The browser sends the code after an export, and null once it is gone. */
export function onBackupCode(message: UiBackupCode) {
  setRecoveryCode(message.code);
}

function Snapshots() {
  return (
    <div class="backups-snapshots">
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">Automatic snapshots</span>
          <span class="setting-note">
            At each start, a copy of your settings, bookmarks, workspaces, site permissions and plugins' settings if they
            changed; a damaged file is restored from the newest copy. Saved passwords are not copied.
          </span>
        </span>
      </div>
      <For each={b()?.atStart ?? []}>{(text) => <p class="setting-error backups-at-start">{text}</p>}</For>
      <p class="setting-note backups-snapshot-list">
        <Show when={(b()?.snapshots.length ?? 0) > 0} fallback="No snapshot yet: the first is taken when the browser starts.">
          Snapshots: {b()?.snapshots.join(", ")}
        </Show>
      </p>
    </div>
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
      class="engine-form backups-export"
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
      <p class="setting-label wide">Export a backup</p>
      <p class="setting-note wide">
        One encrypted file with your settings, bookmarks, workspaces, containers, site permissions, plugins, keyrings and saved
        passwords, written to your download folder. History and open tabs are never in it. Saved passwords stay locked by their
        keyrings' own passwords or recovery codes inside the file.
      </p>
      <div class="wide">
        <ChoiceList
          label="How the backup is protected"
          options={[
            { value: "code", label: "A new recovery code", note: "Shown once; the strongest protection" },
            { value: "passphrase", label: "A passphrase", note: `At least ${min()} characters` },
          ]}
          value={mode()}
          set={(value) => setMode(value as "code" | "passphrase")}
        />
      </div>
      <Show when={mode() === "passphrase"}>
        <label class="engine-field wide">
          <span>Passphrase</span>
          <input ref={first} name="backup_passphrase" type="password" autocomplete="off" />
        </label>
        <label class="engine-field wide">
          <span>Passphrase again</span>
          <input ref={second} name="backup_passphrase_again" type="password" autocomplete="off" />
        </label>
      </Show>
      <Show when={problem()}>
        <p class="setting-error wide" role="alert">
          {problem()}
        </p>
      </Show>
      <div class="engine-form-actions wide">
        <button type="submit" class="button primary" id="backup-export" disabled={!!b()?.busy}>
          {b()?.busy === "export" ? "Exporting…" : "Export"}
        </button>
      </div>
      <Show when={b()?.exported}>
        {(path) => (
          <p class="setting-note wide backups-exported">
            Written to <code>{path()}</code>. Old backups keep working with the passphrase or code they were made with: delete the
            ones you no longer need.
          </p>
        )}
      </Show>
      <For each={b()?.leftOut ?? []}>{(text) => <p class="setting-error wide backups-left-out">Left out: {text}</p>}</For>
      <Show when={recoveryCode()}>
        {(code) => (
          <div class="wide backups-code" role="status">
            <p class="setting-note">
              The backup's recovery code. Write it down: it is shown only now, and without it the backup cannot be opened.
            </p>
            <p class="setting-label">
              <code>{code()}</code>
            </p>
            <div class="engine-form-actions">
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
    <ul class="setting-note wide backups-summary">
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

function ImportForm() {
  let secret!: HTMLInputElement;
  return (
    <form
      class="engine-form backups-import"
      aria-label="Import a backup"
      onSubmit={(e) => {
        e.preventDefault();
        run({ do: "check", secret: secret.value });
        secret.value = "";
      }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <p class="setting-label wide">Import a backup</p>
      <Show
        when={!b()?.staged}
        fallback={
          <>
            <p class="setting-note wide backups-staged" role="status">
              The backup is imported when the browser starts again. Quit and start the browser to finish.
            </p>
            <div class="engine-form-actions wide">
              <button type="button" class="button" id="backup-cancel" onClick={() => run({ do: "cancel" })}>
                Cancel the import
              </button>
            </div>
          </>
        }
      >
        <div class="setting wide">
          <span class="setting-text">
            <span class="setting-note">{b()?.chosen ? `File: ${b()?.chosen}` : "Nothing changes until you confirm."}</span>
          </span>
          <button type="button" class="button" id="backup-choose" onClick={() => run({ do: "choose" })}>
            Choose a file…
          </button>
        </div>
        <Show when={b()?.chosen && !b()?.checked}>
          <label class="engine-field wide">
            <span>Passphrase or recovery code</span>
            <input ref={secret} name="backup_secret" type="password" autocomplete="off" />
          </label>
          <div class="engine-form-actions wide">
            <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
              Cancel
            </button>
            <button type="submit" class="button primary" id="backup-open" disabled={!!b()?.busy}>
              {b()?.busy === "check" ? "Opening…" : "Open"}
            </button>
          </div>
        </Show>
        <Show when={b()?.checked}>
          {(summary) => (
            <>
              <SummaryList summary={summary()} />
              <p class="setting-note wide backups-replaces">
                It replaces this profile's settings, bookmarks, workspaces, containers, site permissions, plugins, keyrings and
                saved passwords when the browser starts again. What is there now, and the cookies and site data of this profile's
                containers, is moved to the backups folder of the profile, not deleted. Keyrings open with their passwords,
                recovery codes or security keys; a TPM of another computer does not open them here.
              </p>
              <div class="engine-form-actions wide">
                <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
                  Cancel
                </button>
                <button type="button" class="button danger" id="backup-confirm" disabled={!!b()?.busy} onClick={() => run({ do: "confirm" })}>
                  Import at the next start
                </button>
              </div>
            </>
          )}
        </Show>
      </Show>
    </form>
  );
}

function BackupsCategory() {
  return (
    <div class="backups-category">
      <Snapshots />
      <ExportForm />
      <ImportForm />
      <Show when={b()?.error}>
        {(error) => (
          <p class="setting-error backups-error" role="alert">
            {error()}
          </p>
        )}
      </Show>
    </div>
  );
}

// Read no state: the settings view draws a category's items again whenever what its
// `sections` read changes, which would empty a passphrase being typed.
const SECTIONS: SettingsSection[] = [
  IMPORT_SECTION,
  {
    title: "Backups",
    items: [
      {
        kind: "custom",
        id: "backups",
        label: "Backups",
        keywords: "snapshots export import restore encrypted recovery code passphrase file",
        render: () => <BackupsCategory />,
      },
    ],
  },
];

// Importing from another browser and backups both move the profile's data in and out:
// one category, so that neither is a page of one button.
registerCategory({
  id: "backups",
  title: "Import & backups",
  description: "Bring data from another browser, keep snapshots, and move the profile to another computer.",
  icon: FileIcon,
  order: 65,
  sections: () => SECTIONS,
});
