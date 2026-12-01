// The TPM access step of the vault card: why the TPM cannot be used and how to fix it.

import { createSignal, Match, onCleanup, Show, Switch } from "solid-js";
import type { UiCard } from "../../bindings/UiCard";
import type { Way } from "../../bindings/Way";
import { CheckIcon, ChipIcon, CopyIcon } from "../../components/icons";
import { act } from "./state";

export type AccessStep = Extract<UiCard, { card: "vault" }>["step"] & { step: "access" };

/** How long "Copied" shows after the command was copied, in ms. */
const COPIED_MS = 1600;

/** How `way` asks, as the card explains it before the click; `helper` is the program. */
function wayText(way: Way | null, helper: string | null): string {
  const program = helper ?? "a helper";
  switch (way) {
    case "kdesu":
      return `KDE's password window (${program}) asks for the password and adds you to the group. Depending on the system it asks for your password or for root's.`;
    case "askpass":
      return `sudo asks for your password in a small window (${program}) and adds you to the group.`;
    case "agent":
      return `No password dialog of your system is running, so the browser starts ${program} for this request only. It asks for an administrator's password in its own window and closes afterwards.`;
    case "terminal":
      return `A terminal window (${program}) opens where sudo asks for your password and adds you to the group.`;
    default:
      return "Your system asks for an administrator's password in its own window and adds you to the group.";
  }
}

/** A way, as named on the button that switches to it. */
function wayName(way: Way): string {
  switch (way) {
    case "polkit":
      return "your system's password dialog";
    case "kdesu":
      return "KDE's password window";
    case "askpass":
      return "sudo's password window";
    case "agent":
      return "a polkit authentication agent";
    case "terminal":
      return "a terminal";
  }
}

/** What the card says while `way` runs. */
function waitText(way: Way | null, helper: string | null): string {
  switch (way) {
    case "kdesu":
      return "Waiting for KDE's password window";
    case "askpass":
      return "Waiting for sudo's password window";
    case "agent":
      return `Starting ${helper ?? "the authentication agent"} for your system's password dialog`;
    case "terminal":
      return "Type your password in the terminal window";
    default:
      return "Waiting for your system's password dialog";
  }
}

/** The command that gives access to the TPM, to run in a terminal, with a copy button. */
function AccessCommand(props: { token: number; command: string }) {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  return (
    <div class="vault-command">
      <code>{props.command}</code>
      <button
        class="icon small"
        classList={{ done: copied() }}
        title="Copy the command"
        aria-label="Copy the command"
        onClick={() => {
          // The browser copies the command it holds; nothing is sent from here.
          act(props.token, { do: "copy_command" });
          setCopied(true);
          clearTimeout(timer);
          timer = setTimeout(() => setCopied(false), COPIED_MS);
        }}
      >
        <Show when={copied()} fallback={<CopyIcon />}>
          <CheckIcon />
        </Show>
      </button>
    </div>
  );
}

/**
 * Access to the TPM is missing: why, and how to get it. "Grant access" has the browser
 * ask the system the best way it has (polkit, kdesu, sudo's askpass window, a polkit
 * agent it starts, or sudo in a terminal), whose own window asks for the password; the
 * browser never asks for it.
 */
export function AccessBody(props: { token: number; step: AccessStep }) {
  const st = () => props.step;
  const [shown, setShown] = createSignal(false);
  const note = () => {
    const n = st().note;
    return n ? n.charAt(0).toUpperCase() + n.slice(1) + "." : null;
  };
  return (
    <div class="vault-access" aria-live="polite">
      <Switch>
        <Match when={st().state === "missing"}>
          <p class="vault-access-lead">Your user cannot use the TPM yet</p>
          <p class="vault-access-text">
            The browser reaches the TPM through <code>/dev/tpmrm0</code>, which only members of the <code>tss</code> group may open.
          </p>
          <Show
            when={st().can_grant}
            fallback={
              <>
                <Show when={note()}>
                  <p class="vault-access-text">{note()}</p>
                </Show>
                <p class="vault-access-text">Run this in a terminal, then log out and back in:</p>
                <AccessCommand token={props.token} command={st().command} />
              </>
            }
          >
            <p class="card-note">{wayText(st().way, st().helper)} The browser never sees the password. Log out and back in afterwards.</p>
            <Show when={st().next}>
              {(next) => (
                <button type="button" class="vault-switch" onClick={() => act(props.token, { do: "other_way" })}>
                  Use {wayName(next())} instead
                </button>
              )}
            </Show>
            <Show
              when={shown()}
              fallback={
                <button type="button" class="vault-switch" onClick={() => setShown(true)}>
                  Show the command to run it yourself
                </button>
              }
            >
              <AccessCommand token={props.token} command={st().command} />
              <Show when={st().terminal}>
                <button type="button" class="vault-switch" onClick={() => act(props.token, { do: "open_terminal" })}>
                  Open a terminal that runs it
                </button>
              </Show>
            </Show>
          </Show>
        </Match>
        <Match when={st().state === "granting"}>
          <div class="vault-wait">
            <span class="vault-pulse" aria-hidden="true">
              <ChipIcon size={24} />
            </span>
            <p>{waitText(st().way, st().helper)}</p>
          </div>
          <Show when={st().way === "terminal"}>
            <p class="vault-access-text centered">The browser notices when you joined the group, and stops waiting after 10 minutes.</p>
          </Show>
        </Match>
        <Match when={st().state === "granted"}>
          <div class="vault-wait vault-granted">
            <span class="vault-done" aria-hidden="true">
              <CheckIcon />
            </span>
            <p>You are in the tss group now</p>
          </div>
          <p class="vault-access-text centered">The change reaches programs at your next login. Log out and back in, then choose this computer's TPM again.</p>
        </Match>
        <Match when={st().state === "relogin"}>
          <p class="vault-access-lead">Log out and back in to use the TPM</p>
          <p class="vault-access-text">
            You are in the <code>tss</code> group, but this session started before you joined it. A new login gives programs, the browser included, the group.
          </p>
        </Match>
        <Match when={st().state === "blocked"}>
          <p class="vault-access-lead">The TPM cannot be opened</p>
          <Show when={note()}>
            <p class="vault-access-text">{note()}</p>
          </Show>
        </Match>
      </Switch>
    </div>
  );
}
