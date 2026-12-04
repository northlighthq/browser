// Sheets that ask or tell: a page's dialog or permission request, and the browser's
// notices.

import { createSignal, For, onMount, Show, type JSX } from "solid-js";
import { shownAddress } from "../app/address";
import type { Permission } from "../bindings/Permission";
import type { RememberScope } from "../bindings/RememberScope";
import type { UiPluginNotice } from "../bindings/UiPluginNotice";
import type { UiPrompt } from "../bindings/UiPrompt";
import type { UiLockedSaves } from "../bindings/UiLockedSaves";
import type { UiRestoreOffer } from "../bindings/UiRestoreOffer";
import type { UiWarning } from "../bindings/UiWarning";
import type { WarningAnswer } from "../bindings/WarningAnswer";
import type { WarningKind } from "../bindings/WarningKind";
import { send } from "../app/bridge";
import {
  BellIcon,
  CameraIcon,
  ClipboardIcon,
  CloseIcon,
  CursorIcon,
  FilesIcon,
  InfoIcon,
  KeyIcon,
  MapPinIcon,
  MicrophoneIcon,
  MonitorIcon,
  PuzzleIcon,
  RestoreIcon,
  SpeakerIcon,
  WarningIcon,
} from "../components/icons";
import { showSettingsCategory } from "../settings/view";

/** What the "remember" switch of a permission request says, by how long the answer is kept. */
const REMEMBER_LABELS: Record<RememberScope, string> = {
  site: "Remember for this site",
  private_session: "Remember until this private session ends",
  until_locked: "Remember until the container locks",
};

/** The symbol of each permission a site can ask for. */
const PERMISSION_ICONS: Record<Permission, () => JSX.Element> = {
  camera: () => <CameraIcon size={18} />,
  microphone: () => <MicrophoneIcon size={18} />,
  location: () => <MapPinIcon size={18} />,
  notifications: () => <BellIcon size={18} />,
  clipboard: () => <ClipboardIcon size={18} />,
  multiple_downloads: () => <FilesIcon size={18} />,
  pointer_lock: () => <CursorIcon size={18} />,
  screen: () => <MonitorIcon size={18} />,
  system_audio: () => <SpeakerIcon />,
};

/** What each kind of warning is about, as its title. */
const WARNING_TITLES: Record<WarningKind, string> = {
  password_typed: "Password typed elsewhere",
  password_sent: "Password sent elsewhere",
  clipboard_command: "Command in your clipboard",
  lookalike: "Lookalike address",
  threat_list: "Dangerous site",
  dialog_flood: "Too many dialogs",
};

/**
 * The head of a sheet: a symbol of what it is about, a title and an optional line
 * under it, and a close button when the sheet has one.
 */
function SheetHead(props: { icon: JSX.Element; danger?: boolean; title: string; sub?: string; onClose?: () => void }) {
  return (
    <div class="prompt-head">
      <span class="prompt-icon" classList={{ danger: props.danger }}>
        {props.icon}
      </span>
      <div class="prompt-heading">
        <div class="prompt-title">{props.title}</div>
        <Show when={props.sub}>{(sub) => <div class="prompt-sub">{sub()}</div>}</Show>
      </div>
      <Show when={props.onClose}>
        {(close) => (
          <button class="icon small prompt-close" title="Dismiss" aria-label="Dismiss" onClick={() => close()()}>
            <CloseIcon size={12} />
          </button>
        )}
      </Show>
    </div>
  );
}

/**
 * A page dialog or permission request, always naming the site that asks. A permission
 * request's answer applies this time only unless the user turns on "remember".
 */
export function PromptSheet(props: { prompt: UiPrompt }) {
  let input: HTMLInputElement | undefined;
  let primary!: HTMLButtonElement;
  const [remember, setRemember] = createSignal(false);
  const answer = (accept: boolean) =>
    send({
      cmd: "answer_prompt",
      id: props.prompt.id,
      accept,
      text: accept ? (input?.value ?? "") : "",
      remember: props.prompt.remember !== null && remember(),
    });
  const site = () => shownAddress(props.prompt.origin, false) || props.prompt.origin || "This page";
  const labels = () => {
    switch (props.prompt.kind) {
      case "permission":
        return { accept: "Allow", decline: "Block" };
      case "leave":
        return { accept: "Leave", decline: "Stay" };
      case "alert":
        return { accept: "OK", decline: null };
      default:
        return { accept: "OK", decline: "Cancel" };
    }
  };
  onMount(() => queueMicrotask(() => (input ?? primary).focus()));

  return (
    <section class="sheet prompt" role="alertdialog" aria-label={`${site()} asks`}>
      <span class="grabber" aria-hidden="true" />
      <Show
        when={props.prompt.kind === "permission"}
        fallback={
          <>
            <div class="prompt-site">{site()}</div>
            <p class="prompt-message">{props.prompt.message}</p>
          </>
        }
      >
        <SheetHead
          icon={
            <For each={props.prompt.permissions.slice(0, 2)}>{(p) => PERMISSION_ICONS[p]()}</For>
          }
          title={site()}
          sub={`wants to ${props.prompt.message}`}
        />
      </Show>
      <Show when={props.prompt.remember}>
        {(scope) => (
          <label class="prompt-remember">
            <span>{REMEMBER_LABELS[scope()]}</span>
            <input type="checkbox" class="switch-input" checked={remember()} onChange={(e) => setRemember(e.currentTarget.checked)} />
          </label>
        )}
      </Show>
      <Show when={props.prompt.kind === "prompt"}>
        <input
          ref={input}
          class="prompt-input"
          type="text"
          value={props.prompt.defaultText}
          aria-label="Answer"
          onKeyDown={(e) => {
            if (e.key === "Enter") answer(true);
            else if (e.key === "Escape") answer(false);
          }}
        />
      </Show>
      <div class="prompt-actions">
        <Show when={labels().decline}>
          {(text) => (
            <button class="button" onClick={() => answer(false)}>
              {text()}
            </button>
          )}
        </Show>
        <button ref={primary} class="button primary" onClick={() => answer(true)}>
          {labels().accept}
        </button>
      </div>
    </section>
  );
}

/**
 * A scam warning about the active tab's page: the site and the fact the browser found.
 * Its buttons are the browser's own; the page never sees them.
 */
export function WarningSheet(props: { warning: UiWarning }) {
  const answer = (answer: WarningAnswer) => send({ cmd: "answer_warning", id: props.warning.id, answer });
  return (
    <section class="sheet prompt warning" role="alertdialog" aria-label={`Warning about ${props.warning.site}`}>
      <span class="grabber" aria-hidden="true" />
      <SheetHead icon={<WarningIcon size={18} />} danger title={WARNING_TITLES[props.warning.kind]} sub={props.warning.site} />
      <p class="prompt-message">{props.warning.text}</p>
      <Show when={props.warning.detail}>{(detail) => <code class="warning-detail">{detail()}</code>}</Show>
      <Show
        when={props.warning.stopped}
        fallback={
          <div class="prompt-actions">
            <button class="button" onClick={() => answer("dismiss")}>
              Dismiss
            </button>
            <button class="button primary" onClick={() => answer("close_tab")}>
              Close tab
            </button>
          </div>
        }
      >
        <div class="prompt-actions stacked">
          <button class="button primary" onClick={() => answer("go_back")}>
            Go back
          </button>
          <Show when={props.warning.goTo}>
            {(site) => (
              <button class="button" onClick={() => answer("go_to")}>
                Go to {site()}
              </button>
            )}
          </Show>
          <button
            class="prompt-anyway"
            title={`Continue to ${props.warning.site}`}
            onClick={() => answer("continue")}
          >
            Continue anyway
          </button>
        </div>
      </Show>
    </section>
  );
}

/** The tabs a protected container had open, offered once it is unlocked again. */
export function RestoreSheet(props: { offer: UiRestoreOffer }) {
  const answer = (restore: boolean) => send({ cmd: "restore_container_tabs", container: props.offer.container, restore });
  return (
    <section class="sheet prompt" role="alertdialog" aria-label={`Tabs of ${props.offer.name}`}>
      <span class="grabber" aria-hidden="true" />
      <SheetHead
        icon={<RestoreIcon size={18} />}
        title="Reopen tabs?"
        sub={`${props.offer.name} had ${props.offer.tabs === 1 ? "1 tab" : `${props.offer.tabs} tabs`} open when it was locked.`}
      />
      <div class="prompt-actions">
        <button class="button" onClick={() => answer(false)}>
          Not now
        </button>
        <button class="button primary" onClick={() => answer(true)}>
          Open again
        </button>
      </div>
    </section>
  );
}

/**
 * Logins saved while the saved passwords were locked, merged at the unlock: how many were
 * added and how many wait for a decision, with the way to the review list. It does not
 * block anything and stays until dismissed.
 */
export function LockedSavesSheet(props: { saves: UiLockedSaves }) {
  const dismiss = () => send({ cmd: "passwords", action: { do: "dismiss_locked_saves" } });
  const count = (n: number) => (n === 1 ? "1 login" : `${n} logins`);
  const text = () => {
    const { added, toDecide } = props.saves;
    const review = `${toDecide === 1 ? "needs" : "need"} review`;
    if (toDecide === 0) return `${count(added)} saved while locked ${added === 1 ? "was" : "were"} added.`;
    if (added === 0) return `${count(toDecide)} saved while locked ${review}.`;
    return `${count(added)} saved while locked ${added === 1 ? "was" : "were"} added; ${toDecide} ${review}.`;
  };
  return (
    <section class="sheet prompt locked-saves" role="status" aria-label="Logins saved while locked">
      <span class="grabber" aria-hidden="true" />
      <SheetHead icon={<KeyIcon size={18} />} title="Saved passwords" sub={text()} />
      <div class="prompt-actions">
        <button class="button" onClick={dismiss}>
          Dismiss
        </button>
        <button
          class="button primary"
          onClick={() => {
            dismiss();
            showSettingsCategory("passwords");
          }}
        >
          {props.saves.toDecide > 0 ? "Review" : "Manage"}
        </button>
      </div>
    </section>
  );
}

/** A notice from a plugin, named after it; its text is the plugin's, shown as plain
 * text. A button runs one of the plugin's commands; the close button dismisses it. */
export function PluginNoticeSheet(props: { notice: UiPluginNotice }) {
  const answer = (command: string | null) => send({ cmd: "plugin_notice", id: props.notice.id, command });
  return (
    <section class="sheet prompt notice plugin-notice-sheet" role="status" data-plugin={props.notice.plugin}>
      <span class="grabber" aria-hidden="true" />
      <SheetHead icon={<PuzzleIcon size={18} />} title={props.notice.name} onClose={() => answer(null)} />
      <p class="prompt-message">{props.notice.text}</p>
      <Show when={props.notice.actions.length > 0}>
        <div class="prompt-actions">
          <For each={props.notice.actions}>
            {(a, i) => (
              <button
                class="button"
                classList={{ primary: i() === props.notice.actions.length - 1 }}
                onClick={() => answer(a.command)}
              >
                {a.title}
              </button>
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}

/** A notice from the browser, until the user dismisses it. */
export function NoticeSheet(props: { notice: string }) {
  return (
    <section class="sheet prompt notice" role="alert">
      <span class="grabber" aria-hidden="true" />
      <SheetHead icon={<InfoIcon size={18} />} title="Notice" />
      <p class="prompt-message">{props.notice}</p>
      <div class="prompt-actions">
        <button class="button primary" onClick={() => send({ cmd: "dismiss_notice" })}>
          OK
        </button>
      </div>
    </section>
  );
}
