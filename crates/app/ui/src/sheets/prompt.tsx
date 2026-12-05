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
import type { SessionAnswer } from "../bindings/SessionAnswer";
import type { UiSessionOffer } from "../bindings/UiSessionOffer";
import type { UiUpdateNotice } from "../bindings/UiUpdateNotice";
import type { UiUpdateStale } from "../bindings/UiUpdateStale";
import type { UiWarning } from "../bindings/UiWarning";
import type { WarningAnswer } from "../bindings/WarningAnswer";
import type { WarningKind } from "../bindings/WarningKind";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import {
  AppWindowIcon,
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
  popups: () => <AppWindowIcon size={18} />,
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
export function SheetHead(props: { icon: JSX.Element; danger?: boolean; title: string; sub?: string; onClose?: () => void }) {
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
 * A page dialog, permission request or blocked pop-up, always naming the site that asks.
 * A permission request's answer applies this time only unless the user turns on
 * "remember"; for a pop-up, remembering "Open" allows the site's pop-ups.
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
      case "popup":
        return { accept: "Open", decline: "Keep blocked" };
      case "leave":
        return { accept: "Leave", decline: "Stay" };
      case "alert":
        return { accept: "OK", decline: null };
      case "print":
        return { accept: "Save as PDF", decline: "Cancel" };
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
 * The tabs earlier runs left, sealed to the saved passwords' keyring: restoring asks for
 * an unlock first when it is locked. "Not now" keeps them for the next start.
 */
export function SessionSheet(props: { offer: UiSessionOffer }) {
  const answer = (answer: SessionAnswer) => send({ cmd: "restore_session", answer });
  const lead = () =>
    props.offer.unclean ? "The browser did not close properly last time." : "Your tabs from last time are saved.";
  const runs = () => (props.offer.sessions === 1 ? "" : ` (from ${props.offer.sessions} runs)`);
  return (
    <section class="sheet prompt session-offer" role="alertdialog" aria-label="Restore tabs">
        <span class="grabber" aria-hidden="true" />
        <div class="prompt-site">Restore tabs</div>
        <p class="prompt-message">
          {lead()} Restore them{runs()}?
          {props.offer.locked ? " They are encrypted: unlock saved passwords to open them." : ""}
        </p>
        <Show when={props.offer.error}>{(error) => <p class="prompt-message error">{error()}</p>}</Show>
        <div class="prompt-actions">
          <button class="button" disabled={props.offer.answering} onClick={() => answer("discard")}>
            Discard
          </button>
          <button class="button" disabled={props.offer.answering} onClick={() => answer("later")}>
            Not now
          </button>
          <button class="button primary" disabled={props.offer.answering} onClick={() => answer("restore")}>
            {props.offer.locked ? "Unlock and restore" : "Restore"}
          </button>
        </div>
    </section>
  );
}

/** The browser started in safe mode because it failed to start several times in a row. */
export function CrashLoopSheet(props: { failures: number }) {
  const dismiss = (startNormally: boolean) => send({ cmd: "dismiss_crash_loop", start_normally: startNormally });
  return (
    <section class="sheet prompt crash-loop" role="alertdialog" aria-label="Safe mode">
      <span class="grabber" aria-hidden="true" />
      <div class="prompt-site">Safe mode</div>
      <p class="prompt-message">
        The browser failed to start {props.failures} times in a row, so it started in safe mode: plugins do not replace
        parts of the interface and themes do not arrange the window. It starts normally once it has closed properly.
      </p>
      <div class="prompt-actions">
        <button class="button" onClick={() => dismiss(false)}>
          Dismiss
        </button>
        <button class="button primary" onClick={() => dismiss(true)}>
          Start normally next time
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

/**
 * A newer release exists: shown once per release, or after every check and at every
 * start while this copy is older than a release's minimum (a security fix).
 */
export function UpdateSheet(props: { update: UiUpdateNotice }) {
  const dismiss = () => send({ cmd: "dismiss_update_notice" });
  return (
    <section
      class="sheet prompt notice update-sheet"
      classList={{ required: props.update.required }}
      role={props.update.required ? "alert" : "status"}
    >
      <span class="grabber" aria-hidden="true" />
      <SheetHead
        icon={props.update.required ? <WarningIcon size={18} /> : <InfoIcon size={18} />}
        danger={props.update.required}
        title={props.update.required ? "Security update" : "Update available"}
        sub={`Version ${props.update.version}`}
        onClose={dismiss}
      />
      <p class="prompt-message">
        {props.update.required
          ? `This copy (${props.update.running}) has a security problem that version ${props.update.version} fixes.`
          : `Version ${props.update.version} is available; this copy is ${props.update.running}.`}{" "}
        {props.update.how}
      </p>
      <div class="prompt-actions">
        <button class="button" onClick={() => send({ cmd: "open_tab", url: props.update.notes })}>
          Release notes
        </button>
        <Show when={ui.settings.installation.managed && ui.settings.installation.mode !== "silent"}>
          <button
            class="button"
            disabled={ui.settings.installation.busy !== null}
            onClick={() => send({ cmd: "installation", action: { do: "update_now" } })}
          >
            Update now
          </button>
        </Show>
        <button class="button primary" onClick={dismiss}>
          OK
        </button>
      </div>
    </section>
  );
}

/**
 * No current release manifest could be had for too long: shown once, since a host or a
 * network that withholds it would otherwise hide a release without a word.
 */
export function UpdateStaleSheet(props: { stale: UiUpdateStale }) {
  const dismiss = () => send({ cmd: "dismiss_update_notice" });
  const since = () => new Date(props.stale.since * 1000).toLocaleDateString();
  return (
    <section class="sheet prompt notice update-stale-sheet" role="status">
      <span class="grabber" aria-hidden="true" />
      <SheetHead icon={<WarningIcon size={18} />} title="Cannot check for updates" sub={`Since ${since()}`} onClose={dismiss} />
      <p class="prompt-message">
        The browser has not been able to get a current list of releases since {since()}, so it cannot tell whether
        this copy is up to date. Something on the network may be keeping updates from it; look for news of a new
        release on the project's site. Last error: {props.stale.why}
      </p>
      <div class="prompt-actions">
        <button class="button primary" onClick={dismiss}>
          OK
        </button>
      </div>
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
