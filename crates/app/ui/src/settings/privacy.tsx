// Privacy: cookies and tracking parameters, the signals sent to sites, WebRTC, the
// connections the browser makes on its own (the update check among them) and SponsorBlock
// (see docs/privacy.md). Ad blocking is in blocking.tsx, threat lists and scam protection
// in security.tsx.

import { Show } from "solid-js";
import type { Choices } from "../bindings/Choices";
import type { InstallKind } from "../bindings/InstallKind";
import type { SponsorBlockChoices } from "../bindings/SponsorBlockChoices";
import type { WebRtc } from "../bindings/WebRtc";
import { send } from "../app/bridge";
import { LockIcon } from "../components/icons";
import { ui } from "../app/store";
import { ago } from "./blocking";
import { registerCategory, type SettingItem } from "./registry";
import { InstallationStatus } from "./installation";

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

/** Changes some privacy choices; the browser gets them all at once. */
const setPrivacy = (change: Partial<Choices>) => send({ cmd: "set_privacy", privacy: { ...ui.settings.privacy, ...change } });
const privacy = () => ui.settings.privacy;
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
