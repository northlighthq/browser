// "Passwords & keys" in the settings: keyrings, their unlock methods, and saved logins.

import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import type { Command } from "../bindings/Command";
import type { Method } from "../bindings/Method";
import type { UiKeyring } from "../bindings/UiKeyring";
import type { UiLogin } from "../bindings/UiLogin";
import { send } from "../bridge";
import { CopyIcon, EditIcon, EyeIcon, KeyIcon, LockIcon, PlusIcon, TrashIcon } from "../icons";
import { registerCategory } from "../settings/registry";
import { ui } from "../store";
import { METHOD_LABELS } from "./methods";
import { revealed, setRevealed } from "./reveal";

const AUTO_LOCK_CHOICES = [5, 15, 30, 60, 240];

function KeyringSetting(props: { keyring: UiKeyring }) {
  const k = () => props.keyring;
  const [removing, setRemoving] = createSignal<string | null>(null);
  const portable = () => k().methods.filter((m) => m.method === "password" || m.method === "recovery_code").length;
  const run = (command: Command) => send(command);
  return (
    <div class="setting column keyring-setting">
      <div class="setting-row">
        <span class="keyring-state" classList={{ open: k().unlocked }}>
          <LockIcon />
        </span>
        <span class="setting-text">
          <span class="setting-label">{k().name}</span>
          <span class="setting-note">
            {k().unlocked ? "Unlocked" : "Locked"}
            {k().unlocked && !k().protected ? " · its key could not be kept out of swap and core dumps" : ""}
          </span>
        </span>
        <Show
          when={k().unlocked}
          fallback={
            <button class="button" onClick={() => run({ cmd: "passwords", action: { do: "unlock", keyring: k().id } })}>
              Unlock
            </button>
          }
        >
          <button class="button" onClick={() => run({ cmd: "passwords", action: { do: "lock" } })}>
            Lock now
          </button>
        </Show>
      </div>
      <ul class="method-list">
        <For each={k().methods}>
          {(slot) => {
            const label = () => (slot.method ? METHOD_LABELS[slot.method].label : "Unknown method");
            const last = () => k().methods.length === 1 || ((slot.method === "password" || slot.method === "recovery_code") && portable() === 1);
            return (
              <li class="method-row">
                <span class="method-icon">{slot.method ? METHOD_LABELS[slot.method].icon() : <LockIcon />}</span>
                <span class="method-label">{label()}</span>
                <Show when={k().unlocked}>
                  <Show when={slot.method === "password"}>
                    <button class="button small" onClick={() => run({ cmd: "passwords", action: { do: "change_password", keyring: k().id, slot: slot.slot } })}>
                      Change
                    </button>
                  </Show>
                  <button
                    class="button small"
                    classList={{ danger: removing() === slot.slot }}
                    disabled={last()}
                    title={last() ? "Every keyring keeps a password or a recovery code" : "Remove this way to unlock"}
                    onClick={() => {
                      if (removing() !== slot.slot) return setRemoving(slot.slot);
                      setRemoving(null);
                      run({ cmd: "passwords", action: { do: "remove_method", keyring: k().id, slot: slot.slot } });
                    }}
                    onBlur={() => removing() === slot.slot && setRemoving(null)}
                  >
                    {removing() === slot.slot ? "Remove?" : "Remove"}
                  </button>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={k().unlocked}>
        <div class="keyring-actions">
          <For each={["password", "security_key", "tpm", "recovery_code"] as Method[]}>
            {(method) => (
              <button class="button small" onClick={() => run({ cmd: "passwords", action: { do: "add_method", keyring: k().id, method } })}>
                <PlusIcon /> {METHOD_LABELS[method].label}
              </button>
            )}
          </For>
          <button
            class="button small"
            title="New keys for everything in this keyring; ways to unlock are set up again and old copies of the keyring stop working with them"
            onClick={() => run({ cmd: "passwords", action: { do: "rotate", keyring: k().id } })}
          >
            Rotate keys
          </button>
        </div>
      </Show>
    </div>
  );
}

function LoginList() {
  const [query, setQuery] = createSignal("");
  const [deleting, setDeleting] = createSignal<string | null>(null);
  const [editing, setEditing] = createSignal<string | null>(null);
  onMount(() => send({ cmd: "passwords", action: { do: "show_logins", open: true } }));
  onCleanup(() => {
    send({ cmd: "passwords", action: { do: "show_logins", open: false } });
    setRevealed(null);
  });
  const shown = () => {
    const q = query().trim().toLowerCase();
    return (ui.passwords.logins ?? []).filter((l) => !q || l.site.includes(q) || l.username.toLowerCase().includes(q));
  };
  const run = (command: Command) => send(command);
  return (
    <div class="setting column login-list">
      <Show
        when={ui.passwords.logins}
        fallback={<span class="setting-note">Unlock the keyring to see the saved logins.</span>}
      >
        <input class="login-search" type="search" placeholder="Search sites and user names" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
        <Show when={shown().length > 0} fallback={<span class="setting-note">{query() ? "Nothing matches." : "No saved logins yet."}</span>}>
          <ul class="login-items">
            <For each={shown()}>
              {(login: UiLogin) => (
                <li class="login-item">
                  <div class="login-item-row">
                    <span class="login-item-text">
                      <span class="login-site">{login.site}</span>
                      <span class="login-user">
                        {login.username || "(no user name)"}
                        {login.container ? ` · ${login.container}` : ""}
                      </span>
                    </span>
                    <Show when={revealed()?.id === login.id}>
                      <code class="login-revealed">{revealed()?.password}</code>
                    </Show>
                    <button class="icon" title="Reveal (asks for an unlock method again)" aria-label="Reveal" onClick={() => run({ cmd: "passwords", action: { do: "reveal", id: login.id } })}>
                      <EyeIcon />
                    </button>
                    <button class="icon" title="Copy (asks for an unlock method again; cleared from the clipboard after 30 s)" aria-label="Copy" onClick={() => run({ cmd: "passwords", action: { do: "copy", id: login.id } })}>
                      <CopyIcon />
                    </button>
                    <button class="icon" title="Edit" aria-label="Edit" onClick={() => setEditing(editing() === login.id ? null : login.id)}>
                      <EditIcon />
                    </button>
                    <button
                      class="icon"
                      classList={{ danger: deleting() === login.id }}
                      title={deleting() === login.id ? "Click again to delete" : "Delete"}
                      aria-label="Delete"
                      onClick={() => {
                        if (deleting() !== login.id) return setDeleting(login.id);
                        setDeleting(null);
                        run({ cmd: "passwords", action: { do: "delete", id: login.id } });
                      }}
                      onBlur={() => deleting() === login.id && setDeleting(null)}
                    >
                      <TrashIcon />
                    </button>
                  </div>
                  <Show when={editing() === login.id}>
                    <LoginEditor login={login} done={() => setEditing(null)} />
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Show>
    </div>
  );
}

function LoginEditor(props: { login: UiLogin; done: () => void }) {
  let user!: HTMLInputElement;
  let password!: HTMLInputElement;
  let note!: HTMLTextAreaElement;
  const save = () => {
    const pw = password.value;
    const text = note.value;
    password.value = "";
    note.value = "";
    send({
      cmd: "passwords",
      action: { do: "edit", id: props.login.id, username: user.value, password: pw === "" ? null : pw, note: text === "" ? null : text },
    });
    props.done();
  };
  onCleanup(() => {
    if (password) password.value = "";
    if (note) note.value = "";
  });
  return (
    <form class="login-editor" onSubmit={(e) => (e.preventDefault(), save())}>
      <label>
        <span>User name</span>
        <input ref={user} value={props.login.username} spellcheck={false} />
      </label>
      <label>
        <span>New password</span>
        <input ref={password} type="password" placeholder="Unchanged" autocomplete="off" />
      </label>
      <label>
        <span>Note</span>
        <textarea ref={note} rows="2" placeholder={props.login.hasNote ? "Unchanged (it has one)" : "None"} />
      </label>
      <div class="card-actions">
        <button type="button" class="button small" onClick={() => props.done()}>
          Cancel
        </button>
        <button type="submit" class="button small primary">
          Save
        </button>
      </div>
    </form>
  );
}

registerCategory({
  id: "passwords",
  title: "Passwords & keys",
  description:
    "Saved logins are encrypted in a keyring that opens with a password, a recovery code, a security key or this computer's TPM. They are filled only when you pick one, only on the site they were saved on, never in private tabs.",
  icon: () => <KeyIcon />,
  order: 42,
  sections: () => {
    const p = ui.passwords;
    if (!p.available) {
      return [{ items: [{ kind: "custom", id: "unavailable", label: "Unavailable", render: () => <div class="setting"><span class="setting-error">{p.message ?? "The key vault is not running."}</span></div> }] }];
    }
    const message = p.message;
    const passwords = p.keyrings.filter((k) => k.passwords);
    const containers = p.keyrings.filter((k) => !k.passwords);
    return [
      {
        title: "Keyrings",
        items: [
          ...(message ? [{ kind: "custom" as const, id: "message", label: "Message", render: () => <div class="setting"><span class="setting-note keyring-message">{message}</span></div> }] : []),
          ...(p.created
            ? passwords.map((k) => ({ kind: "custom" as const, id: `keyring-${k.id}`, label: k.name, render: () => <KeyringSetting keyring={k} /> }))
            : [
                {
                  kind: "custom" as const,
                  id: "create",
                  label: "Set up saved passwords",
                  render: () => (
                    <button class="setting container-add" onClick={() => send({ cmd: "passwords", action: { do: "create" } })}>
                      <PlusIcon />
                      <span class="setting-label">Set up saved passwords</span>
                    </button>
                  ),
                },
              ]),
          ...containers.map((k) => ({ kind: "custom" as const, id: `keyring-${k.id}`, label: k.name, render: () => <KeyringSetting keyring={k} /> })),
          {
            kind: "custom" as const,
            id: "new-protected",
            label: "New protected container",
            render: () => (
              <button class="setting container-add" onClick={() => send({ cmd: "passwords", action: { do: "new_protected_container" } })}>
                <PlusIcon />
                <span class="setting-label">New protected container</span>
              </button>
            ),
          },
        ],
      },
      {
        title: "Locking",
        items: [
          {
            kind: "choice",
            id: "auto-lock",
            label: "Lock after",
            note: "Unlocked keyrings lock after this long without use",
            layout: "segmented",
            options: AUTO_LOCK_CHOICES.map((m) => ({ value: String(m), label: m >= 60 ? `${m / 60} h` : `${m} min` })),
            value: () => String(p.autoLockMinutes),
            set: (value) => send({ cmd: "passwords", action: { do: "set_auto_lock", minutes: Number(value) } }),
          },
        ],
      },
      {
        title: "Saved logins",
        items: [{ kind: "custom", id: "logins", label: "Saved logins", render: () => <LoginList /> }],
      },
    ];
  },
});
