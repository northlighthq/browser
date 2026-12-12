// What each kind of notice says and offers, in the shared anatomy (card.tsx). Where it
// is drawn is decided by the browser (`notices::arrange`) and drawn by host.tsx.

import { createSignal, For, onCleanup, onMount, Show, type JSX } from "solid-js";
import { shownAddress } from "../app/address";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { Notice } from "../bindings/Notice";
import type { Permission } from "../bindings/Permission";
import type { PromptKind } from "../bindings/PromptKind";
import type { RememberScope } from "../bindings/RememberScope";
import type { SessionAnswer } from "../bindings/SessionAnswer";
import type { NoticeTopic } from "../bindings/NoticeTopic";
import type { UiLockedSaves } from "../bindings/UiLockedSaves";
import type { UiPluginNotice } from "../bindings/UiPluginNotice";
import type { UiProgramLink } from "../bindings/UiProgramLink";
import type { UiPrompt } from "../bindings/UiPrompt";
import type { UiRestoreOffer } from "../bindings/UiRestoreOffer";
import type { UiSessionOffer } from "../bindings/UiSessionOffer";
import type { UiClearNotice } from "../bindings/UiClearNotice";
import type { UiUpdateNotice } from "../bindings/UiUpdateNotice";
import type { UiUpdateStale } from "../bindings/UiUpdateStale";
import type { UiWarning } from "../bindings/UiWarning";
import type { WarningAnswer } from "../bindings/WarningAnswer";
import type { WarningKind } from "../bindings/WarningKind";
import {
  AppWindowIcon,
  BellIcon,
  CameraIcon,
  ClipboardIcon,
  CodeIcon,
  CursorIcon,
  DownloadIcon,
  FilesIcon,
  InfoIcon,
  KeyIcon,
  LinkIcon,
  MapPinIcon,
  MicrophoneIcon,
  MonitorIcon,
  OpenIcon,
  PrinterIcon,
  KeyboardIcon,
  PuzzleIcon,
  ReloadIcon,
  RestoreIcon,
  SearchIcon,
  ShieldIcon,
  SparkleIcon,
  SpeakerIcon,
  BoxIcon,
  FileIcon,
  WarningIcon,
  BookIcon,
} from "../components/icons";
import { showSettingsCategory } from "../settings/view";
import { NoticeActions, NoticeCard, NoticeHead, NoticeText } from "./card";

/** What the "remember" switch of a permission request says, by how long the answer is kept. */
const REMEMBER_LABELS: Record<RememberScope, string> = {
  site: "Remember for this site",
  private_session: "Remember until this private session ends",
  until_locked: "Remember until the container locks",
};

/** The symbol of each permission a site can ask for. */
const PERMISSION_ICONS: Record<Permission, () => JSX.Element> = {
  camera: () => <CameraIcon size={16} />,
  microphone: () => <MicrophoneIcon size={16} />,
  location: () => <MapPinIcon size={16} />,
  notifications: () => <BellIcon size={16} />,
  clipboard: () => <ClipboardIcon size={16} />,
  multiple_downloads: () => <FilesIcon size={16} />,
  pointer_lock: () => <CursorIcon size={16} />,
  screen: () => <MonitorIcon size={16} />,
  system_audio: () => <SpeakerIcon />,
  popups: () => <AppWindowIcon size={16} />,
};

/** What a page's dialog is, as the line under the site's name, and its symbol. */
const DIALOGS: Record<Exclude<PromptKind, "permission">, { sub: string; icon: () => JSX.Element }> = {
  alert: { sub: "says", icon: () => <InfoIcon size={16} /> },
  confirm: { sub: "asks", icon: () => <InfoIcon size={16} /> },
  prompt: { sub: "asks", icon: () => <InfoIcon size={16} /> },
  leave: { sub: "Leave this page? What you changed may not be saved.", icon: () => <WarningIcon size={16} /> },
  popup: { sub: "Pop-up blocked", icon: () => <AppWindowIcon size={16} /> },
  print: { sub: "Print", icon: () => <PrinterIcon /> },
  external: { sub: "Link to another program", icon: () => <OpenIcon /> },
  external_refused: { sub: "Link to another program refused", icon: () => <WarningIcon size={16} /> },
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

/** The title and symbol of the browser's messages, by what they are about. */
const TOPICS: Record<NoticeTopic, { title: string; icon: () => JSX.Element }> = {
  address: { title: "Address not opened", icon: () => <SearchIcon /> },
  files: { title: "File chooser", icon: () => <FileIcon /> },
  downloads: { title: "Downloads", icon: () => <DownloadIcon /> },
  containers: { title: "Containers", icon: () => <BoxIcon /> },
  passwords: { title: "Saved passwords", icon: () => <KeyIcon size={16} /> },
  dev_tools: { title: "Developer tools", icon: () => <CodeIcon /> },
  backups: { title: "Backups", icon: () => <RestoreIcon size={16} /> },
  session: { title: "Restored tabs", icon: () => <ReloadIcon /> },
  protection: { title: "Browser protection", icon: () => <ShieldIcon /> },
  installation: { title: "Installation", icon: () => <DownloadIcon /> },
  extensions: { title: "Chrome extensions", icon: () => <PuzzleIcon size={16} /> },
  accessibility: { title: "Keyboard navigation", icon: () => <KeyboardIcon /> },
  other_programs: { title: "Links from other programs", icon: () => <AppWindowIcon /> },
  screen_sharing: { title: "Screen sharing", icon: () => <MonitorIcon /> },
  bookmarks: { title: "Bookmarks", icon: () => <BookIcon /> },
  links: { title: "Links not opened", icon: () => <LinkIcon /> },
};

/** The buttons of a page's dialog or request: the answer that refuses first, when there is one. */
function promptLabels(kind: PromptKind): { accept: string; decline: string | null } {
  switch (kind) {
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
    case "external":
      return { accept: "Open", decline: "Cancel" };
    case "external_refused":
      return { accept: "OK", decline: null };
    default:
      return { accept: "OK", decline: "Cancel" };
  }
}

/**
 * A page dialog, permission request or blocked pop-up, always naming the site that asks.
 * A permission request's answer applies this time only unless the user turns on
 * "remember"; for a pop-up, remembering "Open" allows the site's pop-ups. Escape gives
 * the answer that refuses (or OK for an alert).
 */
export function PromptNotice(props: { prompt: UiPrompt }) {
  let input: HTMLInputElement | undefined;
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
  const labels = () => promptLabels(props.prompt.kind);
  const permission = () => props.prompt.kind === "permission";
  const dialog = () => (props.prompt.kind === "permission" ? null : DIALOGS[props.prompt.kind]);
  const promptIcon = () => {
    const first = props.prompt.permissions[0];
    if (first) return PERMISSION_ICONS[first]();
    return dialog()?.icon() ?? <ShieldIcon />;
  };
  return (
    <NoticeCard
      class="prompt"
      tone="accent"
      role="alertdialog"
      label={`${site()} asks`}
      focus
      onEscape={() => answer(labels().decline === null)}
    >
      <NoticeHead
        tone="accent"
        icon={promptIcon()}
        title={site()}
        sub={(permission() ? `wants to ${props.prompt.message}` : dialog()?.sub) ?? ""}
      />
      <Show when={!permission() && props.prompt.message}>
        <NoticeText>{props.prompt.message}</NoticeText>
      </Show>
      <Show when={props.prompt.remember}>
        {(scope) => (
          <label class="notice-remember">
            <span>{REMEMBER_LABELS[scope()]}</span>
            <input type="checkbox" class="switch-input" checked={remember()} onChange={(e) => setRemember(e.currentTarget.checked)} />
          </label>
        )}
      </Show>
      <Show when={props.prompt.kind === "prompt"}>
        <input
          ref={input}
          class="notice-input"
          type="text"
          value={props.prompt.defaultText}
          aria-label="Answer"
          onKeyDown={(e) => {
            if (e.key === "Enter") answer(true);
          }}
        />
      </Show>
      <NoticeActions>
        <Show when={labels().decline}>
          {(text) => (
            <button class="button" onClick={() => answer(false)}>
              {text()}
            </button>
          )}
        </Show>
        <button class="button primary" onClick={() => answer(true)}>
          {labels().accept}
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/**
 * A scam warning about the active tab's page: the site and the fact the browser found.
 * Its buttons are the browser's own; the page never sees them. It is never dismissed by
 * itself, and Escape dismisses it only while the page was not stopped.
 */
export function WarningNotice(props: { warning: UiWarning }) {
  const answer = (answer: WarningAnswer) => send({ cmd: "answer_warning", id: props.warning.id, answer });
  return (
    <NoticeCard
      class="warning"
      tone="danger"
      role="alertdialog"
      label={`Warning about ${props.warning.site}`}
      focus
      onEscape={props.warning.stopped ? undefined : () => answer("dismiss")}
    >
      <NoticeHead icon={<WarningIcon size={16} />} tone="danger" title={WARNING_TITLES[props.warning.kind]} sub={props.warning.site} />
      <NoticeText>{props.warning.text}</NoticeText>
      <Show when={props.warning.detail}>{(detail) => <code class="warning-detail">{detail()}</code>}</Show>
      <Show
        when={props.warning.stopped}
        fallback={
          <NoticeActions>
            <button class="button" onClick={() => answer("dismiss")}>
              Dismiss
            </button>
            <button class="button primary" onClick={() => answer("close_tab")}>
              Close tab
            </button>
          </NoticeActions>
        }
      >
        <NoticeActions stacked>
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
          <button class="notice-anyway" title={`Continue to ${props.warning.site}`} onClick={() => answer("continue")}>
            Continue anyway
          </button>
        </NoticeActions>
      </Show>
    </NoticeCard>
  );
}

/** One of the browser's own messages, titled by what it is about, until dismissed. */
export function BrowserNotice(props: { notice: Notice; more?: number | undefined }) {
  const dismiss = () => send({ cmd: "dismiss_notice", id: props.notice.id });
  const topic = () => TOPICS[props.notice.topic];
  const tone = () => (props.notice.level === "info" ? "neutral" : "danger");
  return (
    <NoticeCard
      class="browser-notice"
      tone={tone()}
      role={props.notice.level === "info" ? "status" : "alert"}
      label={topic().title}
      onEscape={dismiss}
    >
      <NoticeHead
        icon={props.notice.level === "info" ? topic().icon() : <WarningIcon size={16} />}
        tone={tone()}
        title={topic().title}
        onClose={dismiss}
      />
      <NoticeText>{props.notice.text}</NoticeText>
      {/* A message only to read still gets a button that says it was read. */}
      <NoticeActions more={props.more}>
        <button class="button primary" onClick={dismiss}>
          OK
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/** The tabs a protected container had open, offered once it is unlocked again. */
export function RestoreNotice(props: { offer: UiRestoreOffer; more?: number | undefined }) {
  const answer = (restore: boolean) => send({ cmd: "restore_container_tabs", container: props.offer.container, restore });
  return (
    <NoticeCard class="container-restore" tone="accent" role="dialog" label={`Tabs of ${props.offer.name}`} onEscape={() => answer(false)}>
      <NoticeHead
        icon={<RestoreIcon size={16} />}
        tone="accent"
        title="Reopen tabs?"
        sub={`${props.offer.name} had ${props.offer.tabs === 1 ? "1 tab" : `${props.offer.tabs} tabs`} open when it was locked.`}
      />
      <NoticeActions more={props.more}>
        <button class="button" onClick={() => answer(false)}>
          Not now
        </button>
        <button class="button primary" onClick={() => answer(true)}>
          Open again
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/**
 * The tabs earlier runs left, sealed to the saved passwords' keyring: restoring asks for
 * an unlock first when it is locked. "Not now" keeps them for the next start.
 */
export function SessionNotice(props: { offer: UiSessionOffer; more?: number | undefined }) {
  const answer = (answer: SessionAnswer) => send({ cmd: "restore_session", answer });
  const sub = () => (props.offer.unclean ? "The browser did not close properly last time." : "Your tabs from last time are saved.");
  const runs = () => (props.offer.sessions === 1 ? "" : ` They come from ${props.offer.sessions} runs.`);
  return (
    <NoticeCard class="session-offer" tone="accent" role="dialog" label="Restore tabs" onEscape={() => answer("later")}>
      <NoticeHead icon={<RestoreIcon size={16} />} tone="accent" title="Restore tabs?" sub={sub()} />
      <Show when={props.offer.locked || runs()}>
        <NoticeText>
          {runs().trim()}
          {props.offer.locked ? `${runs() ? " " : ""}They are encrypted: restoring asks you to unlock saved passwords.` : ""}
        </NoticeText>
      </Show>
      <Show when={props.offer.error}>{(error) => <NoticeText error>{error()}</NoticeText>}</Show>
      <NoticeActions more={props.more}>
        <button class="button notice-quiet" disabled={props.offer.answering} onClick={() => answer("discard")}>
          Discard
        </button>
        <button class="button" disabled={props.offer.answering} onClick={() => answer("later")}>
          Not now
        </button>
        <button class="button primary" disabled={props.offer.answering} onClick={() => answer("restore")}>
          {props.offer.locked ? "Unlock and restore" : "Restore"}
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/** The browser started in safe mode because it failed to start several times in a row. */
export function CrashLoopNotice(props: { failures: number; more?: number | undefined }) {
  const dismiss = (startNormally: boolean) => send({ cmd: "dismiss_crash_loop", start_normally: startNormally });
  return (
    <NoticeCard class="crash-loop" tone="danger" role="alert" label="Safe mode" onEscape={() => dismiss(false)}>
      <NoticeHead icon={<WarningIcon size={16} />} tone="danger" title="Safe mode" sub={`The browser failed to start ${props.failures} times in a row.`} />
      <NoticeText>
        Plugins do not replace parts of the interface and themes do not arrange the window. It starts normally once it has
        closed properly.
      </NoticeText>
      <NoticeActions more={props.more}>
        <button class="button" onClick={() => dismiss(false)}>
          Dismiss
        </button>
        <button class="button primary" onClick={() => dismiss(true)}>
          Start normally next time
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/**
 * Installed plugins that hold what starts only once the browser has checked, with the
 * saved passwords' keyring, that no other program installed or changed them. Unlock
 * opens the keyring's card; they start once the check passes. "Not now" hides it for
 * the session; they still wait, and their pages in Settings say why.
 */
export function PluginsWaitingNotice(props: { names: string[]; more?: number | undefined }) {
  const run = (action: "unlock_waiting" | "dismiss_waiting") => send({ cmd: "plugins", action: { do: action } });
  const names = () => (props.names.length === 1 ? props.names[0] : `${props.names.slice(0, -1).join(", ")} and ${props.names[props.names.length - 1]}`);
  return (
    <NoticeCard class="plugins-waiting" role="status" label="Plugins waiting" onEscape={() => run("dismiss_waiting")}>
      <NoticeHead icon={<KeyIcon size={16} />} title="Saved passwords" sub={`${names()} ${props.names.length === 1 ? "waits" : "wait"} to start`} onClose={() => run("dismiss_waiting")} />
      <NoticeText>
        Unlock saved passwords so the browser can check that no other program installed or changed {props.names.length === 1 ? "it" : "them"}.
      </NoticeText>
      <NoticeActions more={props.more}>
        <button class="button" onClick={() => run("dismiss_waiting")}>
          Not now
        </button>
        <button class="button primary" onClick={() => run("unlock_waiting")}>
          Unlock
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/**
 * Logins saved while the saved passwords were locked, merged at the unlock: how many were
 * added and how many wait for a decision, with the way to the review list. It does not
 * block anything and stays until dismissed.
 */
export function LockedSavesNotice(props: { saves: UiLockedSaves; more?: number | undefined }) {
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
    <NoticeCard class="locked-saves" role="status" label="Logins saved while locked" onEscape={dismiss}>
      <NoticeHead icon={<KeyIcon size={16} />} title="Saved passwords" sub={text()} onClose={dismiss} />
      <NoticeActions more={props.more}>
        <button
          class="button primary"
          onClick={() => {
            dismiss();
            showSettingsCategory("passwords");
          }}
        >
          {props.saves.toDecide > 0 ? "Review" : "Manage"}
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/** A notice from a plugin, named after it; its text is the plugin's, shown as plain
 * text. A button runs one of the plugin's commands; the close button dismisses it. */
export function PluginNotice(props: { notice: UiPluginNotice; more?: number | undefined }) {
  const answer = (command: string | null) => send({ cmd: "plugin_notice", id: props.notice.id, command });
  return (
    <NoticeCard class="plugin-notice" role="status" label={`${props.notice.name}: notice`} data={props.notice.plugin} onEscape={() => answer(null)}>
      <NoticeHead icon={<PuzzleIcon size={16} />} title={props.notice.name} sub="Plugin" onClose={() => answer(null)} />
      <NoticeText>{props.notice.text}</NoticeText>
      <Show
        when={props.notice.actions.length > 0}
        fallback={
          <NoticeActions more={props.more}>
            <button class="button primary" onClick={() => answer(null)}>
              OK
            </button>
          </NoticeActions>
        }
      >
        <NoticeActions more={props.more}>
          <For each={props.notice.actions}>
            {(a, i) => (
              <button class="button" classList={{ primary: i() === props.notice.actions.length - 1 }} onClick={() => answer(a.command)}>
                {a.title}
              </button>
            )}
          </For>
        </NoticeActions>
      </Show>
    </NoticeCard>
  );
}

/**
 * A newer release exists: shown once per release, or after every check and at every
 * start while this copy is older than a release's minimum (a security fix).
 */
export function UpdateNotice(props: { update: UiUpdateNotice; more?: number | undefined }) {
  const dismiss = () => send({ cmd: "dismiss_update_notice" });
  return (
    <NoticeCard
      class="update"
      tone={props.update.required ? "danger" : "neutral"}
      role={props.update.required ? "alert" : "status"}
      label={props.update.required ? "Security update" : "Update available"}
      onEscape={dismiss}
    >
      <NoticeHead
        icon={props.update.required ? <WarningIcon size={16} /> : <SparkleIcon size={16} />}
        tone={props.update.required ? "danger" : "neutral"}
        title={props.update.required ? "Security update" : "Update available"}
        sub={`Version ${props.update.version}; this copy is ${props.update.running}`}
        onClose={dismiss}
      />
      <NoticeText>
        {props.update.required ? `This copy has a security problem that version ${props.update.version} fixes. ` : ""}
        {props.update.how}
      </NoticeText>
      <NoticeActions more={props.more}>
        <button class="button" onClick={() => send({ cmd: "open_tab", url: props.update.notes })}>
          Release notes
        </button>
        {/* An installation from the AppImage whose updater waits for the user (ADR 0058). */}
        <Show when={ui.settings.installation.managed && ui.settings.installation.mode !== "silent"}>
          <button
            class="button primary"
            disabled={ui.settings.installation.busy !== null}
            onClick={() => send({ cmd: "installation", action: { do: "update_now" } })}
          >
            Update now
          </button>
        </Show>
      </NoticeActions>
    </NoticeCard>
  );
}

/**
 * No current release manifest could be had for too long: shown once, since a host or a
 * network that withholds it would otherwise hide a release without a word.
 */
export function UpdateStaleNotice(props: { stale: UiUpdateStale; more?: number | undefined }) {
  const dismiss = () => send({ cmd: "dismiss_update_notice" });
  const since = () => new Date(props.stale.since * 1000).toLocaleDateString();
  return (
    <NoticeCard class="update-stale" tone="danger" role="status" label="Cannot check for updates" onEscape={dismiss}>
      <NoticeHead icon={<WarningIcon size={16} />} tone="danger" title="Cannot check for updates" sub={`Since ${since()}`} onClose={dismiss} />
      <NoticeText>
        The browser cannot tell whether this copy is up to date: something on the network may be keeping the list of
        releases from it. Look for news of a new release on the project's site. Last error: {props.stale.why}
      </NoticeText>
      <NoticeActions more={props.more}>
        <button class="button primary" onClick={dismiss}>
          OK
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}

/** "Clear" closed this window's unpinned tabs, with an Undo that reopens them while it shows. */
export function ClearToast(props: { notice: UiClearNotice }) {
  const text = () => (props.notice.count === 1 ? "Closed 1 tab" : `Closed ${props.notice.count} tabs`);
  return (
    <div class="notice-toast clear-notice" role="status" title={text()}>
      <span class="notice-toast-text">{text()}</span>
      <Show when={props.notice.undoable}>
        <button class="button small" title={`Undo: ${text()}`} aria-label={`Undo: ${text()}`} onClick={() => send({ cmd: "undo_clear", notice: props.notice.id })}>
          <span class="notice-toast-label">Undo</span>
          <span class="notice-toast-icon">
            <RestoreIcon size={14} />
          </span>
        </button>
      </Show>
    </div>
  );
}

/** How long Open ignores the pointer and the keyboard after the card appears, in ms. */
const PROGRAM_LINK_ARM_MS = 600;

/**
 * A link another program handed the browser, waiting for Open or Don't open
 * (`program_links` in the browser). It names the site, in ASCII so that a lookalike shows
 * as one, and the whole address on request; a local page by its file name, with its
 * whole path always shown. "Don't open" takes the keyboard and Open stays off for a
 * moment, so a key or click meant for something else opens nothing.
 */
export function ProgramLinkNotice(props: { link: UiProgramLink; more?: number | undefined }) {
  const [address, setAddress] = createSignal(false);
  const [armed, setArmed] = createSignal(false);
  let decline: HTMLButtonElement | undefined;
  const answer = (open: boolean) => send({ cmd: "answer_program_link", id: props.link.id, open });
  onMount(() => {
    queueMicrotask(() => decline?.focus({ preventScroll: true }));
    const timer = setTimeout(() => setArmed(true), PROGRAM_LINK_ARM_MS);
    onCleanup(() => clearTimeout(timer));
  });
  const sub = () => {
    const waiting = props.link.more === 1 ? " 1 more link waits." : props.link.more > 1 ? ` ${props.link.more} more links wait.` : "";
    const what = props.link.file === null ? "this site" : "this file from your computer";
    return `Another program wants to open ${what}.${waiting}`;
  };
  return (
    <NoticeCard
      class="program-link"
      tone="accent"
      role="alertdialog"
      label={props.link.file === null ? `Another program wants to open ${props.link.site}` : `Another program wants to open the file ${props.link.file}`}
      onEscape={() => answer(false)}
    >
      <NoticeHead
        icon={props.link.file === null ? <AppWindowIcon size={16} /> : <FilesIcon size={16} />}
        tone="accent"
        title={props.link.site}
        sub={sub()}
      />
      <NoticeText>It opens in a tab marked as opened by another program, in the group "From other apps".</NoticeText>
      <Show
        when={props.link.file}
        fallback={
          <Show
            when={address()}
            fallback={
              <button class="button notice-quiet program-link-show" onClick={() => setAddress(true)}>
                Show the whole address
              </button>
            }
          >
            <p class="notice-text program-link-url">{props.link.url}</p>
          </Show>
        }
      >
        {(file) => <p class="notice-text program-link-file">{file()}</p>}
      </Show>
      <NoticeActions more={props.more}>
        <button ref={decline} class="button program-link-decline" onClick={() => answer(false)}>
          Don't open
        </button>
        <button class="button primary program-link-open" disabled={!armed()} onClick={() => answer(true)}>
          Open
        </button>
      </NoticeActions>
    </NoticeCard>
  );
}
