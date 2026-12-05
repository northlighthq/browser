// Privacy: ad and tracker blocking, the filter lists, the signals sent to sites,
// cookies and tracking parameters, WebRTC, and the connections the browser makes on its
// own, the update check among them (see docs/privacy.md).

import { Show } from "solid-js";
import type { Choices } from "../bindings/Choices";
import type { FilterList } from "../bindings/FilterList";
import type { InstallKind } from "../bindings/InstallKind";
import type { ScamChoices } from "../bindings/ScamChoices";
import type { SponsorBlockChoices } from "../bindings/SponsorBlockChoices";
import type { WebRtc } from "../bindings/WebRtc";
import { send } from "../app/bridge";
import { LockIcon } from "../components/icons";
import { ui } from "../app/store";
import { registerCategory, type SettingItem } from "./registry";
import { InstallationStatus } from "./installation";

const listState = (list: FilterList) => ui.settings.filters.lists.find((l) => l.list === list);

/** "3 hours ago" for a time in seconds since 1970. */
function ago(seconds: number): string {
  const minutes = Math.max(0, Math.round((Date.now() / 1000 - seconds) / 60));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

function listNote(list: FilterList): string {
  const state = listState(list);
  if (!state) return "";
  const updated = state.updated === null ? null : `updated ${ago(state.updated)}`;
  if (state.error) return updated ? `Update failed, using the copy ${updated}: ${state.error}` : `Not available: ${state.error}`;
  if (updated) return `U${updated.slice(1)}`;
  if (!state.enabled) return "Off";
  return ui.settings.filters.updating ? "Downloading" : "Not downloaded yet";
}

function ListsUpdate() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Lists are checked for updates daily</span>
        <Show
          when={ui.settings.filters.error}
          fallback={<span class="setting-note">{ui.settings.filters.updating ? "Updating" : "Downloaded over HTTPS and checked before use"}</span>}
        >
          {(error) => <span class="setting-error">{error()}</span>}
        </Show>
      </span>
      <button class="button" disabled={ui.settings.filters.updating} onClick={() => send({ cmd: "update_filter_lists" })}>
        Update now
      </button>
    </div>
  );
}

const updates = () => ui.settings.updates;
/** How each kind of installation is described next to the version. */
const INSTALL_KINDS: Record<InstallKind, string> = {
  system: "installed by a package",
  app_image: "an AppImage",
  developer: "a developer build",
  other: "not installed by a package",
};

/** What the update check says it does, or why it does not run. */
function updateCheckNote(): string {
  const u = updates();
  if (!u.available) return u.off ?? "Off";
  const root = ui.settings.installation.managed
    ? ". The installation's own updater (the system's, not this setting) also asks daily, and in the silent mode downloads and installs new releases"
    : ". It never downloads a release";
  return `Once a day, asks ${u.host} for the list of releases: two plain requests that carry nothing about you${root}`;
}

/** This copy's version, and what the last check found. */
function UpdateStatus() {
  const u = () => updates();
  const kind = () => (u().kind ? `, ${INSTALL_KINDS[u().kind as InstallKind]}` : "");
  const found = () => {
    const { newest, checked } = u();
    if (newest === null) return u().available && u().enabled ? "Not checked yet" : null;
    return `Newest release: ${newest}${checked === null ? "" : `, checked ${ago(checked)}`}`;
  };
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">
          This copy: {u().version}
          {kind()}
        </span>
        <Show when={u().error} fallback={<Show when={found()}>{(text) => <span class="setting-note">{text()}</span>}</Show>}>
          {(error) => <span class="setting-error">The last check failed: {error()}</span>}
        </Show>
      </span>
    </div>
  );
}

/** What the scriptlet code in use is, or why there is none; and whether it updates. */
function ScriptletsStatus() {
  const status = () => ui.settings.filters.scriptlets;
  const state = () => {
    const s = status();
    if (s.downloading) return "Downloading from uBlock Origin's repository on GitHub";
    if (s.version) return `In use: uBlock Origin ${s.version}, commit ${(s.commit ?? "").slice(0, 12)}, checked before every use`;
    if (!s.enabled) return "Off: nothing is downloaded and no scriptlet runs";
    if (s.error) return "Not in use";
    return "Not downloaded yet";
  };
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">{state()}</span>
        <Show when={status().error}>{(error) => <span class="setting-error">{error()}</span>}</Show>
        <Show when={status().enabled && status().updatesOff}>{(why) => <span class="setting-note">{why()}</span>}</Show>
      </span>
    </div>
  );
}

/** Changes some privacy choices; the browser gets them all at once. */
const setPrivacy = (change: Partial<Choices>) => send({ cmd: "set_privacy", privacy: { ...ui.settings.privacy, ...change } });
const privacy = () => ui.settings.privacy;
/** Changes one scam protection; the browser gets them all at once. */
const setScam = (change: Partial<ScamChoices>) => send({ cmd: "set_scam_protection", scam: { ...ui.settings.scam, ...change } });
const sponsorblock = () => ui.settings.sponsorblock;
/** Changes some SponsorBlock choices; the browser gets them all at once. */
const setSponsorBlock = (change: Partial<SponsorBlockChoices>) =>
  send({ cmd: "set_sponsor_block", sponsorblock: { ...ui.settings.sponsorblock, ...change } });
/** The segment categories SponsorBlock skips when chosen: setting key, label, note. */
const SPONSOR_CATEGORIES: [Exclude<keyof SponsorBlockChoices, "enabled">, string, string][] = [
  ["sponsor", "Sponsors", "Paid promotions and paid referrals"],
  ["selfpromo", "Unpaid self-promotion", "Merchandise, donations and the creator's other channels"],
  ["interaction", "Interaction reminders", "Asking to like, subscribe or follow"],
  ["intro", "Intros", "Intro animations and pauses without content"],
  ["outro", "Endcards and credits", "Credits and end screens"],
  ["preview", "Previews and recaps", "Clips of what is coming or was already shown"],
  ["music_offtopic", "Non-music sections", "Talk and other parts of music videos that are not music"],
  ["filler", "Filler and tangents", "Asides and jokes not needed to follow the video"],
];

registerCategory({
  id: "privacy",
  title: "Privacy",
  icon: LockIcon,
  order: 40,
  sections: () => [
    {
      title: "Blocking",
      items: [
        {
          kind: "toggle",
          id: "ad-blocking",
          label: "Block ads and trackers",
          note: "By the filter lists below. The shield in the address bar allows a site until the browser closes",
          value: () => ui.settings.adBlocking,
          set: (enabled) => send({ cmd: "set_ad_blocking", enabled }),
        },
        {
          kind: "toggle",
          id: "scriptlets",
          label: "Remove video ads and anti-blocker walls with scriptlets",
          note:
            "Downloads uBlock Origin's scriptlets, code by the uBlock Origin authors under the GPL version 3, from its " +
            "repository on GitHub, and runs them in the pages that the uBlock filters and Quick fixes lists name, " +
            "before the page's own scripts, for example to remove the ads in YouTube's videos. Only files whose " +
            "SHA-256 matches a reviewed release are used. Turning it on also turns those two lists on",
          value: () => ui.settings.filters.scriptlets.enabled,
          set: (enabled) => send({ cmd: "set_scriptlets", enabled }),
        },
        { kind: "custom", id: "scriptlets-status", label: "Scriptlet code", render: () => <ScriptletsStatus /> },
      ],
    },
    {
      title: "Filter lists",
      items: [
        ...ui.settings.filters.lists.filter((entry) => !entry.threat).map(
          (entry): SettingItem => ({
            kind: "toggle",
            id: `list-${entry.list}`,
            label: entry.name,
            note: () => listNote(entry.list),
            value: () => listState(entry.list)?.enabled ?? false,
            set: (enabled) => send({ cmd: "set_filter_list", list: entry.list, enabled }),
          }),
        ),
        { kind: "custom", id: "lists-update", label: "Update filter lists now", render: () => <ListsUpdate /> },
      ],
    },
    {
      title: "Threat lists",
      items: [
        ...ui.settings.filters.lists
          .filter((entry) => entry.threat)
          .map(
            (entry): SettingItem => ({
              kind: "toggle",
              id: `list-${entry.list}`,
              label: entry.name,
              // Off, the list's source and terms say why; on, its state, then its source
              // and terms, which its licence asks to name.
              note: () =>
                listState(entry.list)?.enabled
                  ? [listNote(entry.list), entry.terms].filter(Boolean).join(". ")
                  : (entry.terms ?? listNote(entry.list)),
              value: () => listState(entry.list)?.enabled ?? false,
              set: (enabled) => send({ cmd: "set_filter_list", list: entry.list, enabled }),
            }),
          ),
        {
          kind: "custom",
          id: "safe-browsing",
          label: "Safe Browsing",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">Safe Browsing is not available</span>
                <span class="setting-note">Google refuses its updates in this browser. The lists above block some malicious sites</span>
              </span>
            </div>
          ),
        },
      ],
    },
    {
      title: "Cookies and tracking",
      items: [
        {
          kind: "toggle",
          id: "third-party-cookies",
          label: "Block third-party cookies",
          note: "Embedded sites cannot use cookies; some sign-ins may break. Always on in private tabs",
          value: () => privacy().block_third_party_cookies,
          set: (block_third_party_cookies) => setPrivacy({ block_third_party_cookies }),
        },
        {
          kind: "toggle",
          id: "strip-tracking",
          label: "Remove tracking parameters from links",
          note: "Removes fbclid, gclid and similar from links to other sites; the shield can keep them",
          value: () => privacy().strip_tracking,
          set: (strip_tracking) => setPrivacy({ strip_tracking }),
        },
        {
          kind: "toggle",
          id: "strip-campaign",
          label: "Also remove campaign parameters (utm_)",
          note: () => (privacy().strip_tracking ? "They tell a site where you found a link" : "Only while tracking parameters are removed"),
          value: () => privacy().strip_campaign,
          set: (strip_campaign) => setPrivacy({ strip_campaign }),
        },
      ],
    },
    {
      title: "Signals to sites",
      items: [
        {
          kind: "toggle",
          id: "gpc",
          label: "Ask sites not to sell or share my data",
          note: "Global Privacy Control: a legal opt-out in some US states. Always on in private tabs",
          value: () => privacy().gpc,
          set: (gpc) => setPrivacy({ gpc }),
        },
        {
          kind: "toggle",
          id: "do-not-track",
          label: "Send Do Not Track (deprecated)",
          note: "An older signal that most sites ignore. It makes the browser easier to tell apart",
          value: () => privacy().do_not_track,
          set: (do_not_track) => setPrivacy({ do_not_track }),
        },
      ],
    },
    {
      title: "Scam protection",
      items: [
        {
          kind: "toggle",
          id: "scam-clipboard-commands",
          label: "Remove commands that pages copy to run",
          note: "Only commands that hide what they do; the sidebar says what was removed",
          value: () => ui.settings.scam.clipboard_commands,
          set: (clipboard_commands) => setScam({ clipboard_commands }),
        },
        {
          kind: "toggle",
          id: "scam-lookalikes",
          label: "Warn about addresses that imitate sites you use",
          note: "Compared with your bookmarks, saved passwords and this session's history; nothing is sent",
          value: () => ui.settings.scam.lookalikes,
          set: (lookalikes) => setScam({ lookalikes }),
        },
        {
          kind: "toggle",
          id: "scam-dialog-floods",
          label: "Stop pages that flood you with dialogs",
          note: "After 3 dialogs in 10 seconds, or a request you refused asked again in the tab",
          value: () => ui.settings.scam.dialog_floods,
          set: (dialog_floods) => setScam({ dialog_floods }),
        },
      ],
    },
    {
      title: "WebRTC",
      items: [
        {
          kind: "choice",
          id: "webrtc",
          label: "Networks calls can use",
          layout: "list",
          options: [
            { value: "public_interface_only", label: "Default route only", note: "Calls work; a VPN or a second network is not revealed" },
            { value: "all", label: "All networks", note: "Local addresses are still hidden behind generated names" },
            { value: "proxy_only", label: "Only through a proxy", note: "No address is revealed; calls without a proxy fail" },
          ],
          value: () => privacy().webrtc,
          set: (webrtc) => setPrivacy({ webrtc: webrtc as WebRtc }),
        },
      ],
    },
    {
      title: "Connections the browser makes",
      items: [
        {
          kind: "toggle",
          id: "component-updates",
          label: "Download components from Google",
          note: "CRLSet and ~20 others, partly over plain HTTP; off means no CRLSet. Applies at restart",
          value: () => privacy().component_updates,
          set: (component_updates) => setPrivacy({ component_updates }),
        },
        {
          kind: "toggle",
          id: "spellcheck",
          label: "Check spelling",
          note: "Downloads a dictionary for each language from Google",
          value: () => privacy().spellcheck,
          set: (spellcheck) => setPrivacy({ spellcheck }),
        },
        {
          kind: "toggle",
          id: "update-check",
          label: "Check for updates",
          note: updateCheckNote,
          value: () => updates().enabled,
          set: (enabled) => send({ cmd: "set_update_check", enabled }),
        },
        { kind: "custom", id: "update-status", label: "Version", render: () => <UpdateStatus /> },
        { kind: "custom", id: "installation", label: "Installation", render: () => <InstallationStatus /> },
      ],
    },
    {
      title: "Sponsored segments on YouTube",
      items: [
        {
          kind: "toggle",
          id: "sponsorblock",
          label: "Skip segments marked on SponsorBlock",
          note: "While a YouTube video is open, sends sponsor.ajay.app 5 characters of a hash of its id; never the address or cookies",
          value: () => sponsorblock().enabled,
          set: (enabled) => setSponsorBlock({ enabled }),
        },
        ...SPONSOR_CATEGORIES.map(
          ([key, label, note]): SettingItem => ({
            kind: "toggle",
            id: `sponsorblock-${key}`,
            label,
            note: () => (sponsorblock().enabled ? note : "Only while segments are skipped"),
            value: () => sponsorblock()[key],
            set: (on) => setSponsorBlock({ [key]: on }),
          }),
        ),
        {
          kind: "custom",
          id: "sponsorblock-attribution",
          label: "SponsorBlock data licence",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">Segment data from SponsorBlock, sponsor.ajay.app, CC BY-NC-SA 4.0</span>
                <span class="setting-note">Marked by its community. This browser only reads it: it never submits or votes</span>
              </span>
            </div>
          ),
        },
      ],
    },
  ],
});
