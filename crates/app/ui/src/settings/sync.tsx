// Sync: the user's bookmarks, settings, themes and shortcuts on their other devices,
// end-to-end encrypted, through storage they own: a folder another program keeps in step,
// or a WebDAV folder (docs/sync.md). The browser does the work; this page sends what the
// user typed and shows what the browser reports in `ui.sync`.

import { createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { SyncAction } from "../bindings/SyncAction";
import type { SyncChoices } from "../bindings/SyncChoices";
import { CheckIcon, FolderIcon, GlobeIcon, LockIcon, ReloadIcon, WarningIcon } from "../components/icons";
import { registerCategory, type SettingsSection } from "./registry";

const run = (action: SyncAction) => send({ cmd: "sync", action });
const y = () => ui.sync;

// One clock for every "2 minutes ago" on the page, ticking while it is shown.
const [now, setNow] = createSignal(Date.now());

function ago(ms: number): string {
  const s = Math.max(0, Math.round((now() - ms) / 1000));
  if (s < 45) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return m === 1 ? "a minute ago" : `${m} minutes ago`;
  const h = Math.round(m / 60);
  if (h < 24) return h === 1 ? "an hour ago" : `${h} hours ago`;
  return new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

function Ticker() {
  onMount(() => {
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 20_000);
    onCleanup(() => clearInterval(timer));
  });
  return null;
}

function Spinner() {
  return <span class="sync-spinner" aria-hidden="true" />;
}

/** The error of the last step, if any, said once where the user looks. */
function ErrorLine() {
  return (
    <Show when={y()?.error}>
      {(error) => (
        <p class="setting-error sync-error" role="alert">
          {error()}
        </p>
      )}
    </Show>
  );
}

// ---------------------------------------------------------------------------
// Connecting storage
// ---------------------------------------------------------------------------

function Connect() {
  const [way, setWay] = createSignal<"folder" | "webdav">("folder");
  let url!: HTMLInputElement;
  let user!: HTMLInputElement;
  let password!: HTMLInputElement;
  const pick = (next: "folder" | "webdav", e: KeyboardEvent | MouseEvent) => {
    setWay(next);
    if (e instanceof KeyboardEvent) (e.currentTarget as HTMLElement).focus();
  };
  // Arrow keys move between the two ways, as in any radio group.
  const arrows = (e: KeyboardEvent) => {
    if (e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      const next = way() === "folder" ? "webdav" : "folder";
      setWay(next);
      document.getElementById(`sync-way-${next}`)?.focus();
    }
  };
  return (
    <div class="sync-connect">
      <p class="sync-lead">
        Choose where your devices meet. Everything is encrypted on this device before it leaves it: the storage keeps files
        only your devices can open.
      </p>
      <div class="sync-ways" role="radiogroup" aria-label="Where to keep the synced data" onKeyDown={arrows}>
        <button
          id="sync-way-folder"
          type="button"
          role="radio"
          class="sync-way"
          aria-checked={way() === "folder"}
          tabindex={way() === "folder" ? 0 : -1}
          onClick={(e) => pick("folder", e)}
        >
          <span class="sync-way-icon">
            <FolderIcon />
          </span>
          <span class="sync-way-text">
            <span class="sync-way-label">A folder</span>
            <span class="sync-way-note">One that Syncthing, a cloud drive's app or a network drive keeps in step</span>
          </span>
        </button>
        <button
          id="sync-way-webdav"
          type="button"
          role="radio"
          class="sync-way"
          aria-checked={way() === "webdav"}
          tabindex={way() === "webdav" ? 0 : -1}
          onClick={(e) => pick("webdav", e)}
        >
          <span class="sync-way-icon">
            <GlobeIcon />
          </span>
          <span class="sync-way-text">
            <span class="sync-way-label">WebDAV</span>
            <span class="sync-way-note">Nextcloud, ownCloud or another WebDAV server</span>
          </span>
        </button>
      </div>
      <Switch>
        <Match when={way() === "folder"}>
          <div class="sync-panel" role="group" aria-label="A folder">
            <p class="setting-note">
              The browser writes only inside a folder of its own there, <code>northlight-sync</code>.
            </p>
            <div class="sync-actions">
              <button type="button" class="button primary" id="sync-choose-folder" onClick={() => run({ do: "choose_folder" })}>
                Choose a folder…
              </button>
            </div>
          </div>
        </Match>
        <Match when={way() === "webdav"}>
          <form
            class="sync-panel engine-form"
            aria-label="WebDAV"
            onSubmit={(e) => {
              e.preventDefault();
              run({ do: "connect_web_dav", url: url.value, user: user.value, password: password.value });
              password.value = "";
            }}
            onKeyDown={(e) => e.stopPropagation()}
          >
            <label class="engine-field wide">
              <span>Address</span>
              <input
                ref={url}
                name="sync_url"
                type="url"
                inputmode="url"
                placeholder="https://cloud.example.org/remote.php/dav/files/you/"
                autocomplete="off"
                spellcheck={false}
                required
              />
            </label>
            <label class="engine-field">
              <span>User name</span>
              <input ref={user} name="sync_user" type="text" autocomplete="off" spellcheck={false} required />
            </label>
            <label class="engine-field">
              <span>App password</span>
              <input ref={password} name="sync_password" type="password" autocomplete="off" required />
            </label>
            <p class="setting-note wide">
              Create an app password in your server's security settings, not your account's own. It is kept encrypted with the
              sync keyring, and sent only to this server, over https.
            </p>
            <div class="engine-form-actions wide">
              <button type="submit" class="button primary" id="sync-connect-webdav">
                Connect
              </button>
            </div>
          </form>
        </Match>
      </Switch>
      <ErrorLine />
    </div>
  );
}

function Connecting() {
  return (
    <div class="sync-step" role="status">
      <div class="sync-step-row">
        <Spinner />
        <span class="setting-label">Checking {y()?.connection}…</span>
      </div>
      <div class="sync-actions">
        <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function DeviceName(props: { ref: (el: HTMLInputElement) => void }) {
  return (
    <label class="engine-field wide sync-name">
      <span>This device's name, as your other devices show it</span>
      <input ref={props.ref} name="sync_device_name" type="text" maxLength={64} value={y()?.suggestedName ?? ""} autocomplete="off" />
    </label>
  );
}

function TurnOn() {
  let name!: HTMLInputElement;
  return (
    <form
      class="sync-step engine-form"
      aria-label="Turn on sync"
      onSubmit={(e) => {
        e.preventDefault();
        run({ do: "turn_on", name: name.value });
      }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <p class="setting-label wide">No synced data there yet</p>
      <p class="setting-note wide">
        Connected to <code>{y()?.connection}</code>. Turning sync on starts it here: you choose how to unlock sync on this
        device, and get a recovery code. Your other devices join with that code, so keep it somewhere safe.
      </p>
      <DeviceName ref={(el) => (name = el)} />
      <ErrorLine />
      <div class="engine-form-actions wide">
        <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
          Cancel
        </button>
        <button type="submit" class="button primary" id="sync-turn-on">
          Turn on sync
        </button>
      </div>
    </form>
  );
}

function Join() {
  let name!: HTMLInputElement;
  let code!: HTMLInputElement;
  const joining = () => y()?.phase === "joining";
  return (
    <form
      class="sync-step engine-form"
      aria-label="Join sync"
      onSubmit={(e) => {
        e.preventDefault();
        run({ do: "join", name: name.value, code: code.value });
        code.value = "";
      }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <p class="setting-label wide">Synced data found</p>
      <p class="setting-note wide">
        <code>{y()?.connection}</code> holds data another device synced. Type the recovery code shown when sync was turned on
        to join it. Its bookmarks, settings, themes and shortcuts then replace this device's where they differ.
      </p>
      <DeviceName ref={(el) => (name = el)} />
      <label class="engine-field wide">
        <span>Recovery code</span>
        <input
          ref={code}
          name="sync_recovery_code"
          type="password"
          autocomplete="off"
          spellcheck={false}
          aria-describedby="sync-code-note"
          required
        />
      </label>
      <p class="setting-note wide" id="sync-code-note">
        Wrong codes make you wait a little longer each time.
      </p>
      <ErrorLine />
      <div class="engine-form-actions wide">
        <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
          Cancel
        </button>
        <button type="submit" class="button primary" id="sync-join" disabled={joining()}>
          <Show when={joining()} fallback="Join">
            <Spinner /> Checking…
          </Show>
        </button>
      </div>
    </form>
  );
}

function Creating() {
  return (
    <div class="sync-step" role="status">
      <div class="sync-step-row">
        <LockIcon />
        <span class="setting-label">Choose how to unlock sync on this device in the card</span>
      </div>
      <p class="setting-note">A password, a security key or this computer's TPM; your other devices keep their own ways.</p>
      <ErrorLine />
      <div class="sync-actions">
        <button type="button" class="button" onClick={() => run({ do: "cancel" })}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function Setup() {
  return (
    <Switch fallback={<Connect />}>
      <Match when={y()?.phase === "connecting"}>
        <Connecting />
      </Match>
      <Match when={y()?.phase === "new"}>
        <TurnOn />
      </Match>
      <Match when={y()?.phase === "join" || y()?.phase === "joining"}>
        <Join />
      </Match>
      <Match when={y()?.phase === "creating"}>
        <Creating />
      </Match>
    </Switch>
  );
}

// ---------------------------------------------------------------------------
// Sync on
// ---------------------------------------------------------------------------

function Status() {
  const state = () => {
    const s = y();
    if (!s) return "idle";
    if (s.locked) return "paused";
    if (s.busy) return "busy";
    if (s.error) return "error";
    return "idle";
  };
  return (
    <div class="sync-status" data-state={state()} role="status" aria-live="polite">
      <span class="sync-status-mark" aria-hidden="true">
        <Switch fallback={<CheckIcon />}>
          <Match when={state() === "paused"}>
            <LockIcon />
          </Match>
          <Match when={state() === "busy"}>
            <span class="sync-status-spin">
              <ReloadIcon />
            </span>
          </Match>
          <Match when={state() === "error"}>
            <WarningIcon />
          </Match>
        </Switch>
      </span>
      <span class="setting-text">
        <span class="setting-label">
          <Switch fallback={y()?.lastSync != null ? `Synced ${ago(y()!.lastSync!)}` : "Not synced yet"}>
            <Match when={state() === "paused"}>Sync is paused while the sync keyring is locked</Match>
            <Match when={y()?.busy === "upload"}>Starting sync…</Match>
            <Match when={y()?.busy === "stop"}>Stopping sync…</Match>
            <Match when={state() === "busy"}>Syncing…</Match>
          </Switch>
        </span>
        <span class="setting-note">
          <Show
            when={state() === "paused"}
            fallback="Changes sync a few seconds after you make them, every five minutes, and when sync is unlocked."
          >
            Nothing is read or written until you unlock it.
          </Show>
        </span>
      </span>
      <Show
        when={state() === "paused"}
        fallback={
          <button type="button" class="button small" id="sync-now" disabled={!!y()?.busy} onClick={() => run({ do: "sync_now" })}>
            Sync now
          </button>
        }
      >
        <button type="button" class="button small primary" id="sync-unlock" onClick={() => run({ do: "unlock" })}>
          Unlock
        </button>
      </Show>
    </div>
  );
}

function Reports() {
  return (
    <>
      <ErrorLine />
      <Show when={(y()?.alerts.length ?? 0) > 0}>
        <div class="sync-alerts" role="alert">
          <span class="sync-alerts-mark" aria-hidden="true">
            <WarningIcon />
          </span>
          <div class="sync-alerts-text">
            <ul>
              <For each={y()?.alerts ?? []}>{(alert) => <li>{alert}</li>}</For>
            </ul>
            <p class="setting-note">
              Nothing that failed these checks was applied. If you did not expect this, stop sync, delete the synced data and turn
              sync on again from a device you trust.
            </p>
          </div>
          <button type="button" class="button small" id="sync-dismiss" onClick={() => run({ do: "dismiss_alerts" })}>
            Dismiss
          </button>
        </div>
      </Show>
      <Show when={(y()?.notes.length ?? 0) > 0}>
        <ul class="sync-notes">
          <For each={y()?.notes ?? []}>{(note) => <li>{note}</li>}</For>
        </ul>
      </Show>
    </>
  );
}

function Devices() {
  return (
    <ul class="sync-devices" aria-label="Devices">
      <For each={y()?.devices ?? []}>
        {(d) => (
          <li class="sync-device">
            <span class="sync-device-name">{d.name || "Unnamed device"}</span>
            <Show when={d.this}>
              <span class="sync-device-badge">This device</span>
            </Show>
            <span class="sync-device-seen">
              <Show when={!d.this && d.lastSeen != null} fallback={d.this ? "" : "No change yet"}>
                Last change {ago(d.lastSeen!)}
              </Show>
            </span>
          </li>
        )}
      </For>
    </ul>
  );
}

function Stop() {
  const [confirming, setConfirming] = createSignal(false);
  const stopping = () => y()?.busy === "stop";
  return (
    <div class="sync-stop">
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">Stop sync on this device</span>
          <span class="setting-note">The synced data stays for your other devices; this one keeps what it has.</span>
        </span>
        <button type="button" class="button" id="sync-stop" disabled={stopping()} onClick={() => run({ do: "stop", delete_data: false })}>
          Stop
        </button>
      </div>
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">Stop sync and delete synced data</span>
          <span class="setting-note">Deletes the browser's files from the storage, which stops sync on every device.</span>
        </span>
        <Show when={!confirming()}>
          <button type="button" class="button danger" id="sync-delete" disabled={stopping()} onClick={() => setConfirming(true)}>
            Delete…
          </button>
        </Show>
      </div>
      <Show when={confirming()}>
        <div class="sync-confirm" role="alertdialog" aria-labelledby="sync-confirm-text">
          <p class="setting-note" id="sync-confirm-text">
            Delete the synced data from the storage? Every device stops syncing. Bookmarks and settings already on each device
            stay there.
          </p>
          <div class="sync-actions">
            <button type="button" class="button" ref={(el) => queueMicrotask(() => el.focus())} onClick={() => setConfirming(false)}>
              Cancel
            </button>
            <button
              type="button"
              class="button danger"
              id="sync-delete-confirm"
              onClick={() => {
                setConfirming(false);
                run({ do: "stop", delete_data: true });
              }}
            >
              Delete synced data
            </button>
          </div>
        </div>
      </Show>
    </div>
  );
}

const CHOICES: { key: keyof SyncChoices; label: string; note: string }[] = [
  { key: "bookmarks", label: "Bookmarks", note: "Added, renamed and removed on every device" },
  { key: "settings", label: "Settings", note: "Layout, search engines, links and caret browsing; never privacy or security choices" },
  { key: "themes", label: "Themes", note: "The chosen theme, its colours and light or dark" },
  { key: "shortcuts", label: "Shortcuts", note: "Keyboard shortcuts, gestures and Vim keys" },
  {
    key: "tabs",
    label: "Open tabs",
    note: "This device's tabs, never private or container ones, listed in History on your other devices; theirs listed here",
  },
];

// Which sections show depends only on the phase, so the settings view does not draw the
// category again while the user types in a form.
function sections(): SettingsSection[] {
  const phase = y()?.phase ?? "off";
  if (phase !== "on") {
    return [
      {
        items: [
          {
            kind: "custom",
            id: "setup",
            label: "Set up sync",
            keywords: "sync connect folder webdav nextcloud owncloud recovery code join turn on devices encrypted",
            render: () => (
              <div class="sync-category">
                <Ticker />
                <Setup />
              </div>
            ),
          },
        ],
        footer:
          "Encrypted with a key only your devices hold, signed by each device, and padded to standard sizes. The storage learns how many files there are and when they change, never what they say.",
      },
    ];
  }
  return [
    {
      items: [
        {
          kind: "custom",
          id: "status",
          label: "Sync status",
          keywords: "last synced sync now unlock paused errors",
          render: () => (
            <div class="sync-category">
              <Ticker />
              <Status />
              <Reports />
            </div>
          ),
        },
      ],
    },
    {
      title: "What syncs",
      items: CHOICES.map((c) => ({
        kind: "toggle" as const,
        id: `sync-${c.key}`,
        label: c.label,
        note: c.note,
        value: () => !!y()?.choices[c.key],
        default: () => ui.defaults?.syncChoices[c.key],
        set: (on: boolean) => {
          const current = y()?.choices;
          if (current) run({ do: "set_choices", choices: { ...current, [c.key]: on } });
        },
      })),
    },
    {
      title: "Devices",
      items: [
        {
          kind: "custom",
          id: "devices",
          label: "Devices",
          keywords: "devices computers remove",
          render: () => <Devices />,
        },
      ],
      footer:
        "Removing one device needs new keys on every other device, which sync cannot do yet. To shut a device out, stop sync and delete the synced data, then turn sync on again from a device you trust and join from the others with the new recovery code.",
    },
    {
      title: "Stop",
      items: [
        {
          kind: "custom",
          id: "stop",
          label: "Stop sync",
          keywords: "stop turn off delete synced data",
          render: () => <Stop />,
        },
      ],
    },
  ];
}

registerCategory({
  id: "sync",
  title: "Sync",
  description: "Your bookmarks, settings, themes and shortcuts on your other devices, end-to-end encrypted.",
  icon: ReloadIcon,
  order: 62,
  sections,
});
