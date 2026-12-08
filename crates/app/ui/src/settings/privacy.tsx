// Privacy: cookies and tracking parameters, the signals sent to sites, WebRTC and the
// connections the browser makes on its own, the update check among them (see
// docs/privacy.md). Ad blocking is in blocking.tsx, threat lists and scam protection in
// security.tsx, SponsorBlock in sponsorblock.tsx.

import { Show } from "solid-js";
import type { Choices } from "../bindings/Choices";
import type { Components } from "../bindings/Components";
import type { InstallKind } from "../bindings/InstallKind";
import type { WebRtc } from "../bindings/WebRtc";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { ago } from "./blocking";
import { registerBrowserPage, type SettingItem } from "./registry";
import { InstallationStatus } from "./installation";
import { showSettingsCategory } from "./view";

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
    <div class="setting report version">
      <span class="brand-tile" aria-hidden="true" />
      <span class="setting-text">
        <span class="setting-label">
          This copy: {u().version}, {u().channel} channel
          {kind()}
        </span>
        <Show when={u().error} fallback={<Show when={found()}>{(text) => <span class="setting-note">{text()}</span>}</Show>}>
          {(error) => <span class="setting-error">The last check failed: {error()}</span>}
        </Show>
      </span>
    </div>
  );
}

const components = () => ui.settings.components;
const COMPONENTS_KEYWORDS = "component updater google crlset pki widevine drm netflix hyphenation restart";

/** Whether a component choice differs from what this start applied. */
const pendingComponents = () =>
  (Object.keys(privacy().components) as (keyof Components)[]).some((k) => privacy().components[k] !== components().startedWith[k]);

/** What Widevine's switch says: what it costs, and what this start did with it. */
function widevineNote(): string {
  const cost =
    "Downloads Google's closed-source Widevine module (about 21 MB) and lets sites play protected video through it. Only a module Google signed is loaded. Needs two restarts: the first downloads it, the second loads it";
  const c = components();
  if (!c.patched || !c.startedWith.widevine) return cost;
  switch (c.widevine) {
    case "loaded":
      return `${cost}. Loaded at this start`;
    case "missing":
      return `${cost}. Not downloaded yet: restart once it has been, a few minutes after this start`;
    case "refused":
      return `${cost}. Refused at this start because ${c.widevineReason ?? "its check failed"}`;
    default:
      return cost;
  }
}

/** One component's switch; turned off and locked on a libcef that cannot apply it. */
function component(key: keyof Components, id: string, label: string, note: string | (() => string)): SettingItem {
  return {
    kind: "toggle",
    id,
    label,
    note,
    value: () => privacy().components[key],
    default: () => ui.defaults?.privacy.components[key],
    set: (on) => setPrivacy({ components: { ...privacy().components, [key]: on } }),
    // A choice made before can still be turned off.
    disabled: () => !components().patched && !privacy().components[key],
  };
}

/** What every component costs, why they cannot be chosen, and the restart that applies a change. */
function ComponentsStatus() {
  const restart = () => pendingComponents() || (components().startedWith.widevine && components().widevine === "missing");
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">
          {components().patched
            ? pendingComponents()
              ? "Changes apply when the browser starts again"
              : "All off by default; Chromium's other components are never downloaded"
            : "Not available: this build's Chromium library lacks the browser's patch"}
        </span>
        <span class="setting-note">
          Each chosen component makes the browser ask Google's update service over HTTPS shortly after every start and every five hours: Google sees your IP address, when the browser runs and which components it has
        </span>
        <Show when={!components().patched && components().refused}>{(why) => <span class="setting-error">{why()}</span>}</Show>
      </span>
      <Show when={components().patched && restart()}>
        <button type="button" class="button" onClick={() => send({ cmd: "restart_browser" })}>
          Restart
        </button>
      </Show>
    </div>
  );
}

/** Changes some privacy choices; the browser gets them all at once. */
const setPrivacy = (change: Partial<Choices>) => send({ cmd: "set_privacy", privacy: { ...ui.settings.privacy, ...change } });
const privacy = () => ui.settings.privacy;
registerBrowserPage("privacy", {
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
          default: () => ui.defaults?.privacy.block_third_party_cookies,
          set: (block_third_party_cookies) => setPrivacy({ block_third_party_cookies }),
        },
        {
          kind: "custom",
          id: "site-data",
          label: "Site data and permissions",
          keywords: "cookies storage sites delete clear manage",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">Site data and permissions</span>
                <span class="setting-note">See and delete what each site keeps, and change what it may use</span>
              </span>
              <button type="button" class="button" id="privacy-manage-sites" onClick={() => showSettingsCategory("sites")}>
                Manage sites
              </button>
            </div>
          ),
        },
        {
          kind: "toggle",
          id: "strip-tracking",
          label: "Remove tracking parameters from links",
          note: "Removes fbclid, gclid and similar from links to other sites; the shield can keep them",
          value: () => privacy().strip_tracking,
          default: () => ui.defaults?.privacy.strip_tracking,
          set: (strip_tracking) => setPrivacy({ strip_tracking }),
        },
        {
          kind: "toggle",
          id: "strip-campaign",
          label: "Also remove campaign parameters (utm_)",
          note: () => (privacy().strip_tracking ? "They tell a site where you found a link" : "Only while tracking parameters are removed"),
          value: () => privacy().strip_campaign,
          default: () => ui.defaults?.privacy.strip_campaign,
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
          default: () => ui.defaults?.privacy.gpc,
          set: (gpc) => setPrivacy({ gpc }),
        },
        {
          kind: "toggle",
          id: "do-not-track",
          label: "Send Do Not Track (deprecated)",
          note: "An older signal that most sites ignore. It makes the browser easier to tell apart",
          value: () => privacy().do_not_track,
          default: () => ui.defaults?.privacy.do_not_track,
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
          default: () => ui.defaults?.privacy.webrtc,
          set: (webrtc) => setPrivacy({ webrtc: webrtc as WebRtc }),
        },
      ],
    },
    {
      title: "Chromium components",
      items: [
        { kind: "custom", id: "components-status", label: "Chromium components", keywords: COMPONENTS_KEYWORDS, render: () => <ComponentsStatus /> },
        component("crl_set", "component-crl-set", "Certificate revocation list (CRLSet)", "Google's list of revoked certificates and keys, checked on every secure connection. Without it a stolen certificate a site revoked still works here"),
        component("pki_metadata", "component-pki-metadata", "Certificate pins and Certificate Transparency logs", "Lets the browser refuse certificates for high-value sites that their owners did not have issued"),
        component("hyphenation", "component-hyphenation", "Hyphenation dictionaries", "Lets pages break words at line ends (CSS hyphens: auto)"),
        component("widevine", "component-widevine", "Play protected video (Netflix and similar)", widevineNote),
      ],
    },
    {
      title: "Connections the browser makes",
      items: [
        {
          kind: "toggle",
          id: "spellcheck",
          label: "Check spelling",
          note: "Downloads a dictionary for each language from Google",
          value: () => privacy().spellcheck,
          default: () => ui.defaults?.privacy.spellcheck,
          set: (spellcheck) => setPrivacy({ spellcheck }),
        },
        {
          kind: "toggle",
          id: "update-check",
          label: "Check for updates",
          note: updateCheckNote,
          value: () => updates().enabled,
          default: () => ui.defaults?.updateCheck,
          set: (enabled) => send({ cmd: "set_update_check", enabled }),
        },
        { kind: "custom", id: "update-status", label: "Version", render: () => <UpdateStatus /> },
        { kind: "custom", id: "installation", label: "Installation", render: () => <InstallationStatus /> },
      ],
    },
  ],
});
