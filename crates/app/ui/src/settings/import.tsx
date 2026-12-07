// Import & backups › Import: bookmarks, passwords, open tabs, cookies and settings from
// another browser on this computer, in three steps: choose a browser and what to bring,
// review what will be read, then see what was imported. The browser decides everything
// (`shell::importer`): this page lists what it was sent and reports what the user chose.
// Nothing is read before the user reviewed what will be read and pressed "Import".

import { createSignal, For, Show } from "solid-js";
import type { ImportAction } from "../bindings/ImportAction";
import type { UiImport } from "../bindings/UiImport";
import type { UiImportProfile } from "../bindings/UiImportProfile";
import { ask, send } from "../app/bridge";
import { CheckIcon } from "../components/icons";
import type { SettingsSection } from "./registry";
import { Steps } from "./steps";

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
  { key: "bookmarks", label: "Bookmarks", note: "Added after yours, without their folders" },
  {
    key: "passwords",
    label: "Passwords",
    note: "Saved encrypted in Passwords & keys; a password you already saved here for the same site and user name is kept",
  },
  { key: "tabs", label: "Open tabs", note: "The tabs of its last session, in a new workspace; each loads when you open it" },
  { key: "settings", label: "Settings", note: "The search engine and the download folder, the only ones with an equivalent here" },
  {
    key: "cookies",
    label: "Cookies",
    note:
      "They keep you signed in to sites, but many sign-ins do not survive the move: sites that bind a session to the " +
      "device it started on (Device Bound Session Credentials) ask you to sign in again. They go into your default " +
      "session, never into private tabs",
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

const STEPS = ["Choose a browser", "Review", "Import"] as const;

/** Which step the flow is at: choosing, reviewing, or done. */
const step = () => (state()?.done ? 2 : state()?.review ? 1 : 0);

const SUPPORTED = "Chrome, Chromium, Brave, Edge, Vivaldi, Opera, Firefox, LibreWolf, Zen and Floorp";

/** Step 1: the browsers found, the one chosen and what to bring from it. */
function Choose() {
  const profiles = () => state()?.profiles ?? [];
  const anything = () => Object.values(kinds()).some(Boolean);
  return (
    <>
      <div class="flow-head">
        <span class="setting-text">
          <span class="setting-label">{state()?.scanned ? "Browsers on this computer" : "Look for other browsers"}</span>
          <span class="setting-note">
            {state()?.scanned ? `Profiles of ${SUPPORTED} that this user has` : `Finds profiles of ${SUPPORTED}. Nothing is read until you review it`}
          </span>
        </span>
        <button
          class="button"
          classList={{ primary: !state()?.scanned }}
          id="import-scan"
          disabled={state()?.busy}
          onClick={() => run({ do: "scan" })}
        >
          {state()?.busy && !state()?.scanned ? "Looking…" : state()?.scanned ? "Look again" : "Look for browsers"}
        </button>
      </div>
      <Show when={state()?.scanned}>
        <div class="option-cards" role="radiogroup" aria-label="Profile to import from">
          <For each={profiles()} fallback={<p class="flow-empty">No other browser was found for this user.</p>}>
            {(p) => (
              <label class="option-card import-profile" classList={{ selected: chosen() === p.key }}>
                <input
                  type="radio"
                  name="import-profile"
                  value={p.key}
                  checked={chosen() === p.key}
                  onChange={() => setChosen(p.key)}
                />
                <span class="setting-text">
                  <span class="setting-label">{p.browser}</span>
                  <span class="setting-note">
                    {p.name}
                    {p.install ? ` · ${p.install}` : ""}
                  </span>
                </span>
              </label>
            )}
          </For>
        </div>
        <Show when={profiles().length > 0}>
          <p class="flow-label">What to bring</p>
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
          <div class="flow-footer">
            <span class="setting-note">
              {!chosen() ? "Choose a profile above." : !anything() ? "Choose something to bring." : "Close the other browser before importing."}
            </span>
            <button
              class="button primary"
              id="import-review"
              disabled={!chosen() || !anything() || state()?.busy}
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

/** Step 2: what importing will read, and the last word before it does. */
function Review() {
  const review = () => state()?.review;
  return (
    <Show when={review()}>
      {(r) => (
        <div class="import-review">
          <div class="flow-head">
            <span class="setting-text">
              <span class="setting-label">{label(r().profile)}</span>
              <span class="setting-note">Importing reads only these files of that profile, on this computer</span>
            </span>
          </div>
          <ul class="flow-list import-plan">
            <For each={r().plan}>{(line) => <li>{line}</li>}</For>
          </ul>
          <Show when={r().held}>
            <p class="flow-problem" role="alert">
              {r().held}
            </p>
          </Show>
          <Show when={r().passwords && !state()?.hasPasswordsKeyring}>
            <p class="flow-problem">Set up Passwords & keys first: imported passwords are saved encrypted there.</p>
          </Show>
          <Show when={r().primaryPassword}>
            <label class="setting">
              <span class="setting-text">
                <span class="setting-label">Primary password</span>
                <span class="setting-note">This Firefox profile protects its passwords with one</span>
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
          <div class="flow-footer">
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
              {state()?.busy ? "Importing…" : "Import"}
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

/** Step 3: what was imported, and the offer to remove secrets from the other browser. */
function Done() {
  const done = () => state()?.done;
  return (
    <Show when={done()}>
      {(d) => (
        <div class="import-done">
          <div class="flow-head">
            <span class="setting-text">
              <span class="setting-label">{d().finishing ? "Finishing…" : `Imported from ${label(d().profile)}`}</span>
              <Show when={d().finishing}>
                <span class="setting-note">Saving what was read; this takes a moment for many passwords</span>
              </Show>
            </span>
          </div>
          <ul class="flow-list done import-results">
            <For each={d().lines}>
              {(line) => (
                <li>
                  <CheckIcon />
                  <span>{line}</span>
                </li>
              )}
            </For>
          </ul>
          <Show when={!d().finishing && (d().offerPasswords || d().offerCookies)}>
            <div class="import-clean">
              <p class="flow-label">
                Remove the {d().offerPasswords ? "passwords" : ""}
                {d().offerPasswords && d().offerCookies ? " and " : ""}
                {d().offerCookies ? "cookies" : ""} from {d().profile.browser}?
              </p>
              <p class="setting-note">
                {d().profile.browser} still keeps what you imported. Programs that steal data from browsers look there first,
                and it is protected there only by your login. You can remove it from {d().profile.browser} now (it must stay
                closed); backups of that profile keep it.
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
              <div class="flow-actions">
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
                  <div class="confirm-row import-confirm" role="alert">
                    <span class="confirm-text">
                      {c().passwords
                        ? `Remove the saved passwords from this ${d().profile.browser} profile? Every one of them is saved here. This cannot be undone.`
                        : `Remove all cookies from this ${d().profile.browser} profile, not only the imported ones? This signs you out of every site in ${d().profile.browser} and cannot be undone.` +
                          (d().cookiesLeftOut > 0
                            ? ` ${d().cookiesLeftOut} of its cookies could not be imported and will be lost.`
                            : "")}
                    </span>
                    <span class="confirm-actions">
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
                    </span>
                  </div>
                )}
              </Show>
            </div>
          </Show>
          <Show when={d().cleaned}>
            {(files) => (
              <div class="import-cleaned">
                <p class="flow-label">Removed from {d().profile.browser}</p>
                <ul class="flow-list done">
                  <For each={files()}>
                    {(f) => (
                      <li>
                        <CheckIcon />
                        <span>{f}</span>
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            )}
          </Show>
          <div class="flow-footer">
            <span />
            <button class="button primary" id="import-close" disabled={d().finishing} onClick={() => run({ do: "close" })}>
              Done
            </button>
          </div>
        </div>
      )}
    </Show>
  );
}

function ImportFlow() {
  return (
    <div class="flow import-category">
      <Steps label="Importing from another browser" steps={STEPS} at={step()} busy={!!state()?.busy || !!state()?.done?.finishing} />
      <Show when={error()}>
        <p class="flow-problem" role="alert">
          {error()}
        </p>
      </Show>
      <Show when={step() === 0}>
        <Choose />
      </Show>
      <Review />
      <Done />
    </div>
  );
}

// Read no state: the settings view draws a page's items again whenever what its
// `sections` read changes, which would lose what is typed.
/** Bookmark files, which every browser can import and export (ADR 0068). */
export const BOOKMARK_FILE_SECTION: SettingsSection = {
  title: "Bookmark files",
  items: [
    {
      kind: "custom",
      id: "bookmark-file",
      label: "Import or export a bookmark file",
      keywords: "bookmarks html netscape file import export favorites",
      render: () => (
        <div class="flow">
          <div class="flow-head">
            <span class="setting-text">
              <span class="setting-label">An HTML bookmark file</span>
              <span class="setting-note">The file every browser can export and import</span>
            </span>
            <span class="flow-buttons">
              <button
                type="button"
                class="button"
                id="bookmark-file-import"
                onClick={() => send({ cmd: "import_bookmark_file", folder: `Imported ${new Date().toLocaleDateString()}` })}
              >
                Import…
              </button>
              <button type="button" class="button" id="bookmark-file-export" onClick={() => send({ cmd: "export_bookmark_file" })}>
                Export…
              </button>
            </span>
          </div>
        </div>
      ),
    },
  ],
  footer:
    "An imported file goes into a new folder at the end of your bookmarks; addresses you already bookmarked are left as they are. " +
    "Only web addresses are read, at most 2000 bookmarks and 500 folders from a file of at most 8 MB. " +
    "An exported file has your folders, titles, tags and when each bookmark was added; colours, icons, notes and smart folders are this browser's own.",
};

/** Importing from another browser: the Import page's first section. */
export const IMPORT_SECTION: SettingsSection = {
  title: "From another browser",
  items: [
    {
      kind: "custom",
      id: "import",
      label: "Import from another browser",
      keywords: "chrome chromium brave edge vivaldi opera firefox librewolf zen floorp bookmarks passwords cookies tabs",
      render: () => <ImportFlow />,
    },
  ],
};
