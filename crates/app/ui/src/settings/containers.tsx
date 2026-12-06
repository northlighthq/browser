// Containers: their names, colours and deletion, and new ones.

import { createSignal, For, Show } from "solid-js";
import type { Container } from "../bindings/Container";
import type { Protection } from "../bindings/Protection";
import { send } from "../app/bridge";
import { editInline } from "../app/editinline";
import { LockIcon } from "../components/icons";
import { COLOR_NAMES } from "../sidebar/spaces";
import { ui } from "../app/store";
import { FolderItem } from "./items";
import { registerBrowserPage, type SettingItem } from "./registry";

/** The container whose delete waits for a second click. */
const [deleting, setDeleting] = createSignal<number | null>(null);

/** What each level of a protected container keeps encrypted, and what it loses. */
const LEVELS: { value: Protection; label: string; note: string }[] = [
  {
    value: "passwords",
    label: "Passwords",
    note: "Its saved passwords are encrypted. Its cookies and site data stay on disk unencrypted, like a plain container's.",
  },
  {
    value: "cookies",
    label: "Cookies",
    note: "Its saved passwords, cookies and open tabs are encrypted. Other site data (local storage, caches) is lost when it locks or the browser closes.",
  },
  {
    value: "everything",
    label: "Everything",
    note: "Its saved passwords, cookies, open tabs and site data (local storage, IndexedDB, caches, private files) are encrypted. Nothing of it but the files you download is written to disk unencrypted.",
  },
];

const [level, setLevel] = createSignal<Protection>("cookies");

/** What level `value` keeps encrypted, in a sentence. */
const noteOf = (value: Protection) => LEVELS.find((l) => l.value === value)?.note ?? "";

/** A level chosen on an existing container but not applied yet, by container. */
const [switching, setSwitching] = createSignal<number | null>(null);

/** What level "everything" does not keep, said before it is chosen. */
function EverythingLimits() {
  return (
    <div class="level-limits">
      <span class="level-limits-title">Not kept</span>
      <ul>
        <li>Storage of sites embedded from other sites</li>
        <li>Keys a site marks as not exportable: some encrypted mail and chat apps ask you to sign in again</li>
        <li>Service workers and cross-site cached responses: offline use and notifications return when the site sets them up again</li>
        <li>Session storage, back and forward history, and unsaved form input</li>
        <li>Site data over 64 MiB or too slow to save at a lock, and changes since the last lock after a crash; the window says when</li>
      </ul>
      <p class="level-warn">
        While it is unlocked, and for a while after it locks, its data is in memory, which the system can write to disk unencrypted:
        swap, hibernation, crash reports.
      </p>
    </div>
  );
}

/** Moves an existing container from "cookies" to "everything", from its next lock on. */
function LevelSwitch(props: { container: Container }) {
  const c = () => props.container;
  const shown = () => (switching() === c().id ? "everything" : (c().protection ?? "cookies"));
  return (
    <>
      <div class="segmented level-switch" role="radiogroup" aria-label="What is encrypted">
        <button
          class="segment"
          classList={{ selected: shown() === "cookies" }}
          role="radio"
          aria-checked={shown() === "cookies"}
          disabled={c().protection === "everything"}
          title={c().protection === "everything" ? "A container keeps its site data once it does" : noteOf("cookies")}
          onClick={() => setSwitching(null)}
        >
          Cookies
        </button>
        <button
          class="segment"
          classList={{ selected: shown() === "everything" }}
          role="radio"
          aria-checked={shown() === "everything"}
          title={noteOf("everything")}
          onClick={() => c().protection !== "everything" && setSwitching(c().id)}
        >
          Everything
        </button>
      </div>
      <Show when={shown() === "everything"}>
        <EverythingLimits />
      </Show>
      <Show when={switching() === c().id}>
        <div class="setting-row level-apply">
          <span class="setting-note">Applies from its next lock, and cannot be changed back.</span>
          <button
            class="button"
            onClick={() => {
              setSwitching(null);
              send({ cmd: "set_container_protection", id: c().id, protection: "everything" });
            }}
          >
            Keep site data
          </button>
        </div>
      </Show>
    </>
  );
}

/** The note a protected container shows for its level. */
function levelNote(c: Container): string {
  const note = LEVELS.find((l) => l.value === (c.protection ?? "cookies"))?.note ?? "";
  return `Protected: its tabs open once it is unlocked. ${note}`;
}

/** Choosing a level, then creating a protected container with it. */
/** Whether the new protected container's choices are shown. */
const [protecting, setProtecting] = createSignal(false);

/**
 * A new protected container: folded to a row until "Set up…", then what it keeps
 * encrypted and the step to choose how it unlocks.
 */
function NewProtected() {
  return (
    <div class="setting column">
      <div class="setting-row">
        <span class="setting-text">
          <span class="setting-label">New protected container</span>
          <span class="setting-note">{protecting() ? noteOf(level()) : "Encrypted, and opened with a password, a security key or this computer"}</span>
        </span>
        <Show when={!protecting()}>
          <button class="button" onClick={() => setProtecting(true)}>
            Set up…
          </button>
        </Show>
      </div>
      <Show when={protecting()}>
        <div class="segmented" role="radiogroup" aria-label="What is encrypted">
          <For each={LEVELS}>
            {(l) => (
              <button
                class="segment"
                classList={{ selected: level() === l.value }}
                role="radio"
                aria-checked={level() === l.value}
                title={l.note}
                onClick={() => setLevel(l.value)}
              >
                {l.label}
              </button>
            )}
          </For>
        </div>
        <Show when={level() === "everything"}>
          <EverythingLimits />
        </Show>
        <div class="setting-row container-new-actions">
          <button class="button" onClick={() => setProtecting(false)}>
            Cancel
          </button>
          <button
            class="button primary"
            onClick={() => {
              setProtecting(false);
              send({ cmd: "passwords", action: { do: "new_protected_container", protection: level() } });
            }}
          >
            Choose how to unlock it…
          </button>
        </div>
      </Show>
    </div>
  );
}

/**
 * Where a container's downloads go: its own folder, else the browser's. Downloaded
 * files are ordinary files, so a protected container says that they are not encrypted.
 */
function ContainerDownloads(props: { container: Container }) {
  const c = () => props.container;
  const where = () => (c().download_dir ? "Chosen for this container" : "The browser's download folder");
  return (
    <FolderItem
      item={{
        kind: "folder",
        id: `container-${c().id}-download-dir`,
        label: "Download folder",
        note: () => (c().keyring ? `${where()}. Downloaded files are not encrypted: they are ordinary files there.` : where()),
        value: () => c().download_dir ?? ui.settings.downloadDir,
        chosen: () => !!c().download_dir,
        choose: () => send({ cmd: "choose_download_dir", container: c().id }),
        problem: () => {
          const p = ui.settings.folderProblem;
          return p && p.container === c().id ? p.message : undefined;
        },
        set: () => send({ cmd: "set_container_download_dir", id: c().id, path: null }),
      }}
    />
  );
}

/**
 * The plugins allowed to ask for protected containers (`containers.protected`), each with a
 * switch that lets it see this one (ADR 0065); the same switches as on each plugin's page.
 */
function ContainerPlugins(props: { container: Container }) {
  const holders = () =>
    ui.plugins.filter((p) => p.grants.some((g) => g.capability === "containers.protected" && g.granted));
  return (
    <Show when={holders().length > 0}>
      <div class="container-plugins">
        <span class="setting-label">Plugins that see it</span>
        <For each={holders()}>
          {(p) => {
            const allowed = () => p.containers.includes(props.container.id);
            return (
              <label class="setting container-plugin" data-plugin={p.id}>
                <span class="setting-text">
                  <span class="setting-label">{p.name}</span>
                  <span class="setting-note">
                    {allowed()
                      ? "Sees its tabs and downloads; what it learns can outlast the lock"
                      : "Its tabs and downloads do not exist for this plugin"}
                  </span>
                </span>
                <input
                  type="checkbox"
                  class="switch-input"
                  checked={allowed()}
                  onChange={(e) => {
                    const on = e.currentTarget.checked;
                    // The browser's state decides; the switch follows its next message.
                    e.currentTarget.checked = allowed();
                    send({ cmd: "plugin_container", plugin: p.id, container: props.container.id, allowed: on });
                  }}
                />
              </label>
            );
          }}
        </For>
      </div>
    </Show>
  );
}

/** One container: name (double-click to rename), colour, download folder, and delete. */
function ContainerSetting(props: { container: Container }) {
  const c = () => props.container;
  const locked = () => !!c().keyring;
  const open = () => ui.passwords.keyrings.some((k) => k.id === c().keyring && k.unlocked);
  const tabs = () => ui.tabs.filter((t) => t.session.kind === "container" && t.session.id === c().id).length;
  let name!: HTMLSpanElement;
  return (
    <div class="setting column container-setting" data-color={c().color}>
      <div class="setting-row">
        <span class="container-dot" />
        <span class="setting-text">
          <span
            ref={name}
            class="setting-label"
            title="Double-click to rename"
            onDblClick={() => editInline(name, c().name, "Container name", (value) => send({ cmd: "rename_container", id: c().id, name: value }))}
          >
            {c().name}
          </span>
          <span class="setting-note">
            {locked()
              ? levelNote(c())
              : `Own cookies and site data${tabs() ? `, ${tabs()} open tab${tabs() === 1 ? "" : "s"}` : ""}`}
          </span>
        </span>
        <Show when={locked()}>
          <span class="container-lock" title={open() ? "Unlocked" : "Locked"}>
            <LockIcon />
          </span>
          <button
            class="button"
            title={open() ? "Saves its tabs encrypted and closes them" : "Asks for its password, then offers its tabs again"}
            onClick={() =>
              send({
                cmd: "passwords",
                action: open() ? { do: "lock_keyring", keyring: c().keyring ?? "" } : { do: "unlock", keyring: c().keyring ?? "" },
              })
            }
          >
            {open() ? "Lock" : "Unlock"}
          </button>
        </Show>
        <button
          class="button"
          classList={{ danger: deleting() === c().id }}
          title={deleting() === c().id ? "Closes its tabs; its data is removed when the browser next starts" : "Delete container"}
          onClick={() => {
            if (deleting() !== c().id) return setDeleting(c().id);
            setDeleting(null);
            send({ cmd: "delete_container", id: c().id });
          }}
          onBlur={() => deleting() === c().id && setDeleting(null)}
        >
          {deleting() === c().id ? "Delete?" : "Delete"}
        </button>
      </div>
      <Show when={c().protection === "cookies" || c().protection === "everything" || (locked() && !c().protection)}>
        <LevelSwitch container={c()} />
      </Show>
      <div class="swatches" role="radiogroup" aria-label="Colour">
        <For each={COLOR_NAMES}>
          {(color) => (
            <button
              class="swatch color-swatch"
              classList={{ selected: c().color === color }}
              data-color={color}
              role="radio"
              aria-checked={c().color === color}
              aria-label={color}
              onClick={() => send({ cmd: "set_container_color", id: c().id, color })}
            />
          )}
        </For>
      </div>
      <ContainerDownloads container={c()} />
      <Show when={locked()}>
        <ContainerPlugins container={c()} />
      </Show>
    </div>
  );
}

registerBrowserPage("containers", {
  description:
    "Each keeps its own cookies and site data. Open one with the box next to New tab (Ctrl+Shift+E).",
  sections: () => [
    ...(ui.containers.length
      ? [
          {
            items: ui.containers.map(
              (c): SettingItem => ({
                kind: "custom",
                id: `container-${c.id}`,
                label: c.name,
                keywords: "download folder plugins",
                render: () => <ContainerSetting container={c} />,
              }),
            ),
          },
        ]
      : []),
    {
      title: "Add",
      items: [
        {
          kind: "custom",
          id: "new-container",
          label: "New container",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">New container</span>
                <span class="setting-note">Its own cookies and site data, kept on disk like the browser's</span>
              </span>
              <button class="button" onClick={() => send({ cmd: "new_container" })}>
                Add
              </button>
            </div>
          ),
        },
        { kind: "custom", id: "new-protected-container", label: "New protected container", render: () => <NewProtected /> },
      ],
    },
  ],
});
