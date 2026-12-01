// Containers: their names, colours and deletion, and new ones.

import { createSignal, For, Show } from "solid-js";
import type { Container } from "../bindings/Container";
import type { Protection } from "../bindings/Protection";
import { send } from "../bridge";
import { editInline } from "../editinline";
import { BoxIcon, LockIcon, PlusIcon } from "../icons";
import { COLOR_NAMES } from "../spaces";
import { ui } from "../store";
import { registerCategory, type SettingItem } from "./registry";

/** The container whose delete waits for a second click. */
const [deleting, setDeleting] = createSignal<number | null>(null);

/** What each level of a protected container keeps encrypted, and what it loses. */
const LEVELS: { value: Protection | "everything"; label: string; note: string }[] = [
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
    note: "Not available yet: nothing of the container on disk unencrypted.",
  },
];

const [level, setLevel] = createSignal<Protection>("cookies");

/** The note a protected container shows for its level. */
function levelNote(c: Container): string {
  const note = LEVELS.find((l) => l.value === (c.protection ?? "cookies"))?.note ?? "";
  return `Protected: its tabs open once it is unlocked. ${note}`;
}

/** Choosing a level, then creating a protected container with it. */
function NewProtected() {
  return (
    <div class="setting column">
      <div class="setting-row">
        <span class="setting-text">
          <span class="setting-label">New protected container</span>
          <span class="setting-note">{LEVELS.find((l) => l.value === level())?.note}</span>
        </span>
      </div>
      <div class="segmented" role="radiogroup" aria-label="What is encrypted">
        <For each={LEVELS}>
          {(l) => (
            <button
              class="segment"
              classList={{ selected: level() === l.value }}
              role="radio"
              aria-checked={level() === l.value}
              disabled={l.value === "everything"}
              title={l.note}
              onClick={() => l.value !== "everything" && setLevel(l.value)}
            >
              {l.label}
            </button>
          )}
        </For>
      </div>
      <button
        class="setting container-add"
        onClick={() => send({ cmd: "passwords", action: { do: "new_protected_container", protection: level() } })}
      >
        <LockIcon />
        <span class="setting-label">Choose how to unlock it…</span>
      </button>
    </div>
  );
}

/** One container: name (double-click to rename), colour, and delete. */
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
    </div>
  );
}

registerCategory({
  id: "containers",
  title: "Containers",
  description:
    "Each container keeps its own cookies and site data in the profile, so sites see separate identities. Open a tab in one with the box button next to New tab (Ctrl+Shift+E), or make it a workspace's default.",
  icon: BoxIcon,
  order: 45,
  sections: () => [
    {
      items: [
        ...ui.containers.map(
          (c): SettingItem => ({ kind: "custom", id: `container-${c.id}`, label: c.name, render: () => <ContainerSetting container={c} /> }),
        ),
        {
          kind: "custom",
          id: "new-container",
          label: "New container",
          render: () => (
            <button class="setting container-add" onClick={() => send({ cmd: "new_container" })}>
              <PlusIcon />
              <span class="setting-label">New container</span>
            </button>
          ),
        },
        { kind: "custom", id: "new-protected-container", label: "New protected container", render: () => <NewProtected /> },
      ],
    },
  ],
});
