// "Passwords & keys" in the settings: the saved passwords' keyring and its unlock
// methods, what it does while locked (saving new logins, user-name hints), the logins
// saved while it was locked that wait for a review, the saved logins, and the ways to
// unlock protected containers' keyrings (which are created, locked and unlocked with
// their containers, in Containers).
//
// What a button asks for that fails is said at the top of the section, with what the
// browser last reported (`passwords.message`), never only in the console. A card a
// button opens hangs from the row the button is on.

import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import type { Method } from "../../bindings/Method";
import type { PasswordsAction } from "../../bindings/PasswordsAction";
import type { UiKeyring } from "../../bindings/UiKeyring";
import type { UiLogin } from "../../bindings/UiLogin";
import type { UiReviewEntry } from "../../bindings/UiReviewEntry";
import type { UiReviewKind } from "../../bindings/UiReviewKind";
import { ask, send } from "../../app/bridge";
import { CheckIcon, ChevronRightIcon, CopyIcon, EditIcon, EyeIcon, KeyIcon, LockIcon, PlusIcon, TrashIcon } from "../../components/icons";
import { registerCategory, type SettingsSection } from "../../settings/registry";
import { ui } from "../../app/store";
import { METHOD_LABELS } from "./methods";
import { revealed, setRevealed } from "./reveal";

const AUTO_LOCK_CHOICES = [5, 15, 30, 60, 240];

// The section's state lives here, not in its items: the settings draw their items
// again whenever the browser's state changes.
const [failure, setFailure] = createSignal<string | null>(null);
const [waysOpen, setWaysOpen] = createSignal(false);
const [removing, setRemoving] = createSignal<string | null>(null);

const capitalized = (text: string) => (text ? text.charAt(0).toUpperCase() + text.slice(1) + (/[.!?]$/.test(text) ? "" : ".") : text);

/**
 * Sends `action`; a card it opens asks in a sheet in the settings' column. A refusal is
 * shown at the top of the section.
 */
function run(action: PasswordsAction) {
  setFailure(null);
  ask({ cmd: "passwords", action }).catch((e: Error) => setFailure(capitalized(e.message)));
}

/** What the section says at its top: a refusal, or what the browser last reported. */
function SectionMessage() {
  const text = () => failure() ?? ui.passwords.message;
  return (
    <Show when={text()} keyed>
      {(t) => (
        <div class="setting passwords-message" classList={{ failed: failure() !== null }} role={failure() ? "alert" : "status"}>
          <span class="setting-note">{t}</span>
        </div>
      )}
    </Show>
  );
}

/** The saved passwords' keyring: whether it is open, Lock or Unlock, and its ways to unlock. */
function PasswordsKeyring(props: { keyring: UiKeyring }) {
  const k = () => props.keyring;
  return (
    <div class="setting column passwords-keyring">
      <div class="setting-row">
        <span class="setting-text">
          <span class="setting-label">Saved passwords</span>
          <span class="setting-note">
            {k().unlocked ? "Unlocked" : "Locked"}
            {k().unlocked && !k().protected ? " · its key could not be kept out of swap and core dumps" : ""}
          </span>
        </span>
        <Show
          when={k().unlocked}
          fallback={
            <button class="button primary" onClick={() => run({ do: "unlock", keyring: k().id })}>
              Unlock
            </button>
          }
        >
          <button class="button" onClick={() => run({ do: "lock_keyring", keyring: k().id })}>
            Lock
          </button>
        </Show>
      </div>
      <button class="ways-toggle" classList={{ open: waysOpen() }} aria-expanded={waysOpen()} onClick={() => setWaysOpen(!waysOpen())}>
        <span class="ways-chevron">
          <ChevronRightIcon />
        </span>
        Ways to unlock
        <span class="ways-count">{methodSummary(k())}</span>
      </button>
      <Show when={waysOpen()}>
        <Ways keyring={k()} />
      </Show>
    </div>
  );
}

/** "Password, recovery code": the keyring's methods in a few words. */
function methodSummary(k: UiKeyring): string {
  const names = k.methods.map((m) => (m.method ? METHOD_LABELS[m.method].label : "Unknown method"));
  const text = names.join(", ").toLowerCase();
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** The keyring's unlock methods, with what can be done to them while it is open. */
function Ways(props: { keyring: UiKeyring }) {
  const k = () => props.keyring;
  const portable = () => k().methods.filter((m) => m.method === "password" || m.method === "recovery_code").length;
  return (
    <div class="ways">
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
                    <button class="button small" onClick={() => run({ do: "change_password", keyring: k().id, slot: slot.slot })}>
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
                      run({ do: "remove_method", keyring: k().id, slot: slot.slot });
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
      <Show when={k().unlocked} fallback={<p class="setting-note ways-note">Unlock to add or change a way to unlock.</p>}>
        <div class="keyring-actions">
          <span class="ways-add">Add</span>
          <For each={["password", "security_key", "tpm", "recovery_code"] as Method[]}>
            {(method) => (
              <button class="button small" onClick={() => run({ do: "add_method", keyring: k().id, method })}>
                <PlusIcon /> {METHOD_LABELS[method].label}
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

/**
 * A protected container's keyring: its state and ways to unlock. It is locked and
 * unlocked with its container, in Containers.
 */
function ContainerKeyring(props: { keyring: UiKeyring }) {
  const k = () => props.keyring;
  return (
    <div class="setting column keyring-setting">
      <div class="setting-row">
        <span class="setting-text">
          <span class="setting-label">{k().name}</span>
          <span class="setting-note">
            {k().unlocked ? "Unlocked" : "Locked"}
            {k().unlocked && !k().protected ? " · its key could not be kept out of swap and core dumps" : ""}
          </span>
        </span>
        <Show when={k().unlocked && !k().sync}>
          <button
            class="button small"
            title="New keys for everything in this keyring; ways to unlock are set up again and old copies of the keyring stop working with them"
            onClick={() => run({ do: "rotate", keyring: k().id })}
          >
            Rotate keys
          </button>
        </Show>
      </div>
      <Ways keyring={k()} />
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
  return (
    <div class="setting column login-list">
      <Show
        when={ui.passwords.logins}
        fallback={<span class="setting-note">{ui.passwords.created ? "Unlock saved passwords to see them." : "Logins you save show here."}</span>}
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
                    <button class="icon" title="Reveal (asks for an unlock method again)" aria-label="Reveal" onClick={() => run({ do: "reveal", id: login.id })}>
                      <EyeIcon />
                    </button>
                    <button class="icon" title="Copy (asks for an unlock method again; cleared from the clipboard after 30 s)" aria-label="Copy" onClick={() => run({ do: "copy", id: login.id })}>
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
                        run({ do: "delete", id: login.id });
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

/** What each kind of review entry is, in a word, and what its buttons do. */
const REVIEW: Record<UiReviewKind, { badge: string; keep: string | null; discard: string }> = {
  added: { badge: "Added", keep: "Keep it", discard: "Discard: delete this login again" },
  conflict: {
    badge: "Clashes",
    keep: "Keep: replace the saved password with this one",
    discard: "Discard: keep the password saved before",
  },
  rejected: { badge: "Not added", keep: "Keep: save this login", discard: "Discard" },
  unreadable: { badge: "Unreadable", keep: null, discard: "Discard: delete the file" },
};

/**
 * Logins saved while the saved passwords were locked that wait for the user: added ones
 * to keep or undo, clashes and rejected ones to decide, unreadable ones to discard.
 * Anything that can write the profile can add such a login, so the list says so.
 */
function ReviewList() {
  const [editing, setEditing] = createSignal<string | null>(null);
  const [discarding, setDiscarding] = createSignal<string | null>(null);
  const added = () => ui.passwords.review.filter((e) => e.kind === "added").length;
  return (
    <div class="setting column review-list">
      <span class="setting-note">
        Saved while these passwords were locked. Any program that can write your profile could have added one too: discard what you do not recognize.
      </span>
      <ul class="login-items">
        <For each={ui.passwords.review}>
          {(entry: UiReviewEntry) => (
            <li class="login-item review-item">
              <div class="login-item-row">
                <span class={`review-badge ${entry.kind}`}>{REVIEW[entry.kind].badge}</span>
                <span class="login-item-text">
                  <span class="login-site">{entry.site || "Unknown site"}</span>
                  <Show when={entry.kind !== "unreadable"}>
                    <span class="login-user">
                      {entry.username || "(no user name)"}
                      {entry.container ? ` · ${entry.container}` : ""}
                    </span>
                  </Show>
                  <Show when={entry.kind === "conflict"}>
                    <span class="review-why">Another password is saved for this user name; nothing was changed.</span>
                  </Show>
                  <Show when={entry.reason}>
                    <span class="review-why">{capitalized(entry.reason)}</span>
                  </Show>
                </span>
                <Show when={REVIEW[entry.kind].keep}>
                  {(title) => (
                    <button class="icon" title={title()} aria-label="Keep" onClick={() => run({ do: "review_keep", id: entry.id, username: null, password: null })}>
                      <CheckIcon />
                    </button>
                  )}
                </Show>
                <Show when={entry.kind !== "unreadable"}>
                  <button class="icon" title="Edit, then keep" aria-label="Edit" onClick={() => setEditing(editing() === entry.id ? null : entry.id)}>
                    <EditIcon />
                  </button>
                </Show>
                <button
                  class="icon"
                  classList={{ danger: discarding() === entry.id }}
                  title={discarding() === entry.id ? "Click again to discard" : REVIEW[entry.kind].discard}
                  aria-label="Discard"
                  onClick={() => {
                    if (discarding() !== entry.id) return setDiscarding(entry.id);
                    setDiscarding(null);
                    run({ do: "review_discard", id: entry.id });
                  }}
                  onBlur={() => discarding() === entry.id && setDiscarding(null)}
                >
                  <TrashIcon />
                </button>
              </div>
              <Show when={editing() === entry.id}>
                <ReviewEditor entry={entry} done={() => setEditing(null)} />
              </Show>
            </li>
          )}
        </For>
      </ul>
      <Show when={added() > 0}>
        <div class="keyring-actions">
          <button class="button small" onClick={() => run({ do: "review_keep_added" })}>
            <CheckIcon /> Keep all added
          </button>
        </div>
      </Show>
    </div>
  );
}

/** Corrects a login saved while locked before keeping it. */
function ReviewEditor(props: { entry: UiReviewEntry; done: () => void }) {
  let user!: HTMLInputElement;
  let password!: HTMLInputElement;
  const save = () => {
    const pw = password.value;
    password.value = "";
    const username = user.value === props.entry.username ? null : user.value;
    run({ do: "review_keep", id: props.entry.id, username, password: pw === "" ? null : pw });
    props.done();
  };
  onCleanup(() => {
    if (password) password.value = "";
  });
  return (
    <form class="login-editor" onSubmit={(e) => (e.preventDefault(), save())}>
      <label>
        <span>User name</span>
        <input ref={user} value={props.entry.username} spellcheck={false} />
      </label>
      <label>
        <span>Password</span>
        <input ref={password} type="password" placeholder="As saved" autocomplete="off" />
      </label>
      <div class="card-actions">
        <button type="button" class="button small" onClick={() => props.done()}>
          Cancel
        </button>
        <button type="submit" class="button small primary">
          Keep
        </button>
      </div>
    </form>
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
    run({ do: "edit", id: props.login.id, username: user.value, password: pw === "" ? null : pw, note: text === "" ? null : text });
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

/**
 * What the saved passwords do while locked. The options are sealed in their keyring, so
 * they can be read and changed only while it is unlocked.
 */
function whileLocked(k: UiKeyring) {
  const options = k.options;
  if (!options) {
    return {
      title: "While locked",
      items: [
        {
          kind: "custom" as const,
          id: "while-locked",
          label: "While locked",
          render: () => (
            <div class="setting">
              <span class="setting-note">
                {k.lockedSaves ? "New logins are saved while locked. " : ""}Unlock saved passwords to change what they do while locked.
              </span>
            </div>
          ),
        },
      ],
    };
  }
  // Read when drawn, not when the section was made: the state changes under it.
  const live = () => ui.passwords.keyrings.find((x) => x.passwords)?.options ?? options;
  return {
    title: "While locked",
    items: [
      {
        kind: "toggle" as const,
        id: "save-while-locked",
        label: "Save new logins while locked",
        note: "A login you save while these passwords are locked is encrypted to them and added at the next unlock. It can be filled only after that.",
        value: () => live().saveWhileLocked,
        default: () => ui.defaults?.saveWhileLocked,
        set: (on: boolean) => run({ do: "set_options", save_while_locked: on, hints: live().hints }),
      },
      {
        kind: "toggle" as const,
        id: "hints-while-locked",
        label: "Show user-name hints while locked",
        note: "The login list shows the start of each user name (joh•••••@gmail.com) before you unlock. Each site's hints are stored under a slow hash of the site, so a copy of your profile does not list your sites, but whoever has one can still test popular sites one by one.",
        value: () => live().hints,
        default: () => ui.defaults?.hintsWhileLocked,
        set: (on: boolean) => run({ do: "set_options", save_while_locked: live().saveWhileLocked, hints: on }),
      },
    ],
  };
}

registerCategory({
  id: "passwords",
  title: "Passwords & keys",
  description:
    "Saved logins, encrypted. Filled only when you pick one, on the site they were saved on, never in private tabs.",
  icon: () => <KeyIcon />,
  order: 42,
  sections: () => {
    const p = ui.passwords;
    if (!p.available) {
      return [{ items: [{ kind: "custom", id: "unavailable", label: "Unavailable", render: () => <div class="setting"><span class="setting-error">{p.message ?? "The key vault is not running."}</span></div> }] }];
    }
    const passwords = p.keyrings.find((k) => k.passwords);
    const containers = p.keyrings.filter((k) => !k.passwords && !k.sync);
    const sync = p.keyrings.find((k) => k.sync);
    const message = failure() ?? p.message;
    const locking: SettingsSection = {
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
          default: () => ui.defaults ? String(ui.defaults.autoLockMinutes) : undefined,
          set: (value) => run({ do: "set_auto_lock", minutes: Number(value) }),
        },
      ],
    };
    return [
      {
        items: [
          ...(message ? [{ kind: "custom" as const, id: "message", label: "Message", render: () => <SectionMessage /> }] : []),
          passwords
            ? { kind: "custom" as const, id: "keyring", label: "Saved passwords", render: () => <PasswordsKeyring keyring={passwords} /> }
            : {
                kind: "custom" as const,
                id: "create",
                label: "Set up saved passwords",
                render: () => (
                  <button class="setting passwords-create" onClick={() => run({ do: "create" })}>
                    <PlusIcon />
                    <span class="setting-text">
                      <span class="setting-label">Set up saved passwords</span>
                      <span class="setting-note">Or save one when a site asks you to sign in.</span>
                    </span>
                  </button>
                ),
              },
          // A scam protection about saved passwords: nothing to compare without them.
          ...(passwords
            ? [
                {
                  kind: "toggle" as const,
                  id: "scam-password-reuse",
                  label: "Warn when a saved password is typed on another site",
                  note: "Compared in this browser, never sent; while locked, by short tags that can match wrongly",
                  value: () => ui.settings.scam.password_reuse,
                  default: () => ui.defaults?.scam.password_reuse,
                  set: (password_reuse: boolean) =>
                    send({ cmd: "set_scam_protection", scam: { ...ui.settings.scam, password_reuse } }),
                },
              ]
            : []),
        ],
      },
      ...(p.review.length
        ? [
            {
              title: "Saved while locked",
              items: [{ kind: "custom" as const, id: "review", label: "Saved while locked", render: () => <ReviewList /> }],
            },
          ]
        : []),
      ...(passwords ? [whileLocked(passwords)] : []),
      // Nothing to lock before a keyring exists.
      ...(passwords || containers.length || sync ? [locking] : []),
      ...(sync
        ? [
            {
              title: "Sync",
              footer: "Unlocking it lets sync run in this session. Its keys cannot be rotated: every device holds them.",
              items: [{ kind: "custom" as const, id: "keyring-sync", label: "Sync", render: () => <ContainerKeyring keyring={sync} /> }],
            },
          ]
        : []),
      ...(containers.length
        ? [
            {
              title: "Protected containers",
              items: containers.map((k) => ({ kind: "custom" as const, id: `keyring-${k.id}`, label: k.name, render: () => <ContainerKeyring keyring={k} /> })),
            },
          ]
        : []),
      ...(passwords
        ? [{ title: "Saved logins", items: [{ kind: "custom" as const, id: "logins", label: "Saved logins", render: () => <LoginList /> }] }]
        : []),
      ...(passwords?.unlocked
        ? [
            {
              title: "Advanced",
              items: [
                {
                  kind: "custom" as const,
                  id: "rotate",
                  label: "Rotate keys",
                  note: "New keys for every saved password",
                  render: () => (
                    <div class="setting">
                      <span class="setting-text">
                        <span class="setting-label">Rotate keys</span>
                        <span class="setting-note">New keys for every saved password. The ways to unlock are set up again; copies of the profile made before keep opening only with the old ones.</span>
                      </span>
                      <button class="button" onClick={() => run({ do: "rotate", keyring: passwords.id })}>
                        Rotate keys
                      </button>
                    </div>
                  ),
                },
              ],
            },
          ]
        : []),
    ];
  },
});
