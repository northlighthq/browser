// Import, the first section of "Import & backups" (backups.tsx): bookmarks, passwords,
// open tabs, cookies and settings from another browser on this computer. The browser decides everything (`shell::importer`): this page lists
// what it was sent and reports what the user chose. Nothing is read before the user
// reviewed what will be read and pressed "Import".

import { createSignal, For, Show } from "solid-js";
import type { ImportAction } from "../bindings/ImportAction";
import type { UiImport } from "../bindings/UiImport";
import type { UiImportProfile } from "../bindings/UiImportProfile";
import { ask } from "../app/bridge";
import type { SettingsSection } from "./registry";

const [state, setState] = createSignal<UiImport | null>(null);
/** A command the browser could not take; its refusal also comes with the next state. */
const [failed, setFailed] = createSignal<string | null>(null);

declare global {
  // The latest import state, read by the end-to-end tests through DevTools. The UI page
  // is never reachable from web content.
  var importState: UiImport | undefined;
}

export function onImport(message: UiImport) {
  globalThis.importState = message;
  setState(message);
}

function run(action: ImportAction): Promise<void> {
  setFailed(null);
  return ask({ cmd: "import", action }).catch((e: Error) => {
    setFailed(e.message);
  });
}

const error = () => state()?.error ?? failed();

/** The kinds of data, in the order they are offered; cookies start off. */
const KINDS = [
  { key: "bookmarks", label: "Bookmarks", note: "Added after yours, without their folders." },
  {
    key: "passwords",
    label: "Passwords",
    note: "Saved encrypted in Passwords & keys. A password you already saved here for the same site and user name is kept.",
  },
  { key: "tabs", label: "Open tabs", note: "The tabs of its last session, in a new workspace; each loads when you open it." },
  { key: "settings", label: "Settings", note: "Only the search engine and the download folder, which have an equivalent here." },
  {
    key: "cookies",
    label: "Cookies",
    note:
      "Cookies are what keeps you signed in to sites. Importing them can keep some of those sign-ins here, but many will not " +
      "survive the move: sites that bind a session to the device it started on (Device Bound Session Credentials) ask you to " +
      "sign in again. They go into your default session, never into private tabs.",
  },
] as const;

type Kind = (typeof KINDS)[number]["key"];

const [chosen, setChosen] = createSignal<string | null>(null);
const [kinds, setKinds] = createSignal<Record<Kind, boolean>>({
  bookmarks: true,
  passwords: true,
  tabs: true,
  settings: true,
  cookies: false,
});
const [primary, setPrimary] = createSignal("");
/** The removal waiting for its confirmation. */
const [confirming, setConfirming] = createSignal<{ passwords: boolean; cookies: boolean } | null>(null);

const label = (p: UiImportProfile) => `${p.browser}${p.install ? ` (${p.install})` : ""}: ${p.name}`;

function Profiles() {
  return (
    <>
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">Import from another browser</span>
          <span class="setting-note">
            Looks for Chrome, Chromium, Brave, Edge, Vivaldi, Opera, Firefox, LibreWolf, Zen and Floorp profiles of this user.
            Nothing is read until you review it.
          </span>
        </span>
        <button class="button" id="import-scan" disabled={state()?.busy} onClick={() => run({ do: "scan" })}>
          {state()?.scanned ? "Look again" : "Look for browsers"}
        </button>
      </div>
      <Show when={state()?.scanned}>
        <div class="import-profiles" role="radiogroup" aria-label="Profile to import from">
          <For each={state()?.profiles ?? []} fallback={<p class="setting-note">No other browser was found.</p>}>
            {(p) => (
              <label class="setting import-profile">
                <input
                  type="radio"
                  name="import-profile"
                  value={p.key}
                  checked={chosen() === p.key}
                  onChange={() => setChosen(p.key)}
                />
                <span class="setting-label">{label(p)}</span>
              </label>
            )}
          </For>
        </div>
        <Show when={(state()?.profiles.length ?? 0) > 0}>
          <div class="import-kinds">
            <For each={KINDS}>
              {(k) => (
                <label class="setting">
                  <span class="setting-text">
                    <span class="setting-label">{k.label}</span>
                    <span class="setting-note">{k.note}</span>
                  </span>
                  <input
                    type="checkbox"
                    class="switch-input"
                    data-kind={k.key}
                    checked={kinds()[k.key]}
                    onChange={(e) => setKinds({ ...kinds(), [k.key]: e.currentTarget.checked })}
                  />
                </label>
              )}
            </For>
          </div>
          <div class="setting import-actions">
            <span class="setting-note">Close the other browser before importing.</span>
            <button
              class="button primary"
              id="import-review"
              disabled={!chosen() || state()?.busy}
              onClick={() => run({ do: "review", profile: chosen() ?? "", ...kinds() })}
            >
              Review…
            </button>
          </div>
        </Show>
      </Show>
    </>
  );
}

function Review() {
  const review = () => state()?.review;
  return (
    <Show when={review()}>
      {(r) => (
        <div class="import-review">
          <p class="setting-label">{label(r().profile)}</p>
          <p class="setting-note">Importing reads only these files of that profile, on this computer:</p>
          <ul class="import-plan">
            <For each={r().plan}>{(line) => <li>{line}</li>}</For>
          </ul>
          <Show when={r().held}>
            <p class="import-error" role="alert">
              {r().held}
            </p>
          </Show>
          <Show when={r().passwords && !state()?.hasPasswordsKeyring}>
            <p class="import-error">Set up Passwords & keys first: imported passwords are saved encrypted there.</p>
          </Show>
          <Show when={r().primaryPassword}>
            <label class="setting">
              <span class="setting-text">
                <span class="setting-label">Primary password</span>
                <span class="setting-note">This Firefox profile protects its passwords with one.</span>
              </span>
              <input
                type="password"
                class="text-input"
                id="import-primary-password"
                autocomplete="off"
                value={primary()}
                onInput={(e) => setPrimary(e.currentTarget.value)}
              />
            </label>
          </Show>
          <div class="setting import-actions">
            <button
              class="button"
              disabled={state()?.busy}
              onClick={() => {
                setPrimary("");
                void run({ do: "close" });
              }}
            >
              Back
            </button>
            <button
              class="button primary"
              id="import-start"
              disabled={state()?.busy}
              onClick={() => {
                const text = primary();
                // The field is cleared as soon as the text is sent (`SecretText`).
                setPrimary("");
                void run(r().primaryPassword ? { do: "start", primary_password: text } : { do: "start" });
              }}
            >
              Import
            </button>
          </div>
        </div>
      )}
    </Show>
  );
}

/** What sync may do to a removal, as specific as the source's settings allow. */
function syncWarning(browser: string, sync: string | null): string {
  if (sync === "on") {
    return `This ${browser} profile has sync turned on: sync may bring back what you remove, or remove it on your other devices too. Turn sync off in ${browser}, or remove them from the account as well.`;
  }
  if (sync === "signed_in") {
    return `This ${browser} profile is signed in to an account, which may keep passwords of its own: ${browser} may download them again after you remove them here.`;
  }
  return `If ${browser} syncs with an account, sync may bring back what you remove, or remove it on your other devices too.`;
}

function Done() {
  const done = () => state()?.done;
  return (
    <Show when={done()}>
      {(d) => (
        <div class="import-done">
          <p class="setting-label">Imported from {label(d().profile)}</p>
          <ul class="import-results">
            <For each={d().lines}>{(line) => <li>{line}</li>}</For>
          </ul>
          <Show when={d().finishing}>
            <p class="setting-note">Finishing…</p>
          </Show>
          <Show when={!d().finishing && (d().offerPasswords || d().offerCookies)}>
            <div class="import-clean">
              <p class="setting-note">
                {d().profile.browser} still keeps the {d().offerPasswords ? "passwords" : ""}
                {d().offerPasswords && d().offerCookies ? " and " : ""}
                {d().offerCookies ? "cookies" : ""} you imported. Programs that steal data from browsers look there first, and
                they are protected there only by your login. You can remove them from {d().profile.browser} now (it must stay
                closed); backups of that profile keep them.
              </p>
              <p class="setting-note" id="import-sync-warning">
                {syncWarning(d().profile.browser, d().sync)}
              </p>
              <Show when={d().offerCookies}>
                <p class="setting-note" id="import-cookies-warning">
                  Removing cookies removes all cookies of this {d().profile.browser} profile, not only the ones you imported,
                  and signs you out of every site in {d().profile.browser}.
                </p>
              </Show>
              <div class="setting import-actions">
                <Show when={d().offerPasswords}>
                  <button class="button" id="import-clean-passwords" onClick={() => setConfirming({ passwords: true, cookies: false })}>
                    Remove passwords from {d().profile.browser}…
                  </button>
                </Show>
                <Show when={d().offerCookies}>
                  <button class="button" id="import-clean-cookies" onClick={() => setConfirming({ passwords: false, cookies: true })}>
                    Remove cookies from {d().profile.browser}…
                  </button>
                </Show>
              </div>
              <Show when={confirming()}>
                {(c) => (
                  <div class="setting import-confirm" role="alert">
                    <span class="setting-note">
                      {c().passwords
                        ? `Remove the saved passwords from this ${d().profile.browser} profile? Every one of them is saved here. This cannot be undone.`
                        : `Remove all cookies from this ${d().profile.browser} profile, not only the imported ones? This signs you out of every site in ${d().profile.browser} and cannot be undone.` +
                          (d().cookiesLeftOut > 0
                            ? ` ${d().cookiesLeftOut} of its cookies could not be imported and will be lost.`
                            : "")}
                    </span>
                    <button class="button" onClick={() => setConfirming(null)}>
                      Keep them
                    </button>
                    <button
                      class="button danger"
                      id="import-clean-confirm"
                      disabled={state()?.busy}
                      onClick={() => {
                        setConfirming(null);
                        void run({ do: "clean", ...c() });
                      }}
                    >
                      Remove
                    </button>
                  </div>
                )}
              </Show>
            </div>
          </Show>
          <Show when={d().cleaned}>
            {(files) => (
              <div class="import-cleaned">
                <p class="setting-note">Removed from {d().profile.browser}:</p>
                <ul>
                  <For each={files()}>{(f) => <li>{f}</li>}</For>
                </ul>
              </div>
            )}
          </Show>
          <div class="setting import-actions">
            <button class="button" id="import-close" disabled={d().finishing} onClick={() => run({ do: "close" })}>
              Done
            </button>
          </div>
        </div>
      )}
    </Show>
  );
}

function ImportCategory() {
  return (
    <div class="import-category">
      <Show when={error()}>
        <p class="import-error" role="alert">
          {error()}
        </p>
      </Show>
      <Show when={!state()?.review && !state()?.done}>
        <Profiles />
      </Show>
      <Review />
      <Done />
    </div>
  );
}

// Read no state: the settings view draws a category's items again whenever what its
// `sections` read changes, which would lose what is typed.
/** Importing from another browser, as a section of its own. */
export const IMPORT_SECTION: SettingsSection = {
  title: "From another browser",
  items: [
    {
      kind: "custom",
      id: "import",
      label: "Import from another browser",
      keywords: "chrome chromium brave edge vivaldi opera firefox librewolf zen floorp bookmarks passwords cookies tabs",
      render: () => <ImportCategory />,
    },
  ],
};
