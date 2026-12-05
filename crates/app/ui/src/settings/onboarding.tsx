// The first-run flow: shown once, over the whole window, on a new profile (the browser
// opens the settings for it and records it as done when they close, see `show_settings`
// in shell/preferences.rs). One screen per step; every step is made of the settings'
// own items (registry.ts), so it changes exactly what the settings change, and each can
// be done later there. "Skip" ends it at once. Nothing is reported about it, not even
// whether it was skipped.

import { createMemo, createSignal, For, Show, type JSX } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { CheckIcon } from "../components/icons";
import { PasswordSheetSlot } from "../sheets/passwords";
import { Item } from "./items";
import { itemByKey, type SettingItem } from "./registry";

/** Ends the flow, finished or skipped alike: the browser shows the pages again. */
const finish = () => send({ cmd: "set_settings_open", open: false });

/** The settings items registered under `keys` (`category/item`) that exist now. */
function Items(props: { keys: string[] }) {
  const items = createMemo(() =>
    props.keys.flatMap((key) => {
      const item = itemByKey(key);
      return item ? [{ key, item }] : [];
    }),
  );
  return (
    <div class="settings-card">
      <For each={items()}>
        {(entry: { key: string; item: SettingItem }) => (
          // The same box as in the settings, so an item's context menu works here too.
          <div class="setting-slot" data-setting={entry.key}>
            <Item item={entry.item} />
          </div>
        )}
      </For>
    </div>
  );
}

const listOn = (list: string) => ui.settings.filters.lists.some((l) => l.list === list && l.enabled);
const listReady = (list: string) => ui.settings.filters.lists.some((l) => l.list === list && l.updated !== null);

/**
 * What is blocked or turned off now, read from the browser's state, in the words of the
 * privacy settings (docs/privacy.md, "Defaults"); nothing here changes it.
 */
const PROTECTIONS: { label: string; note: () => string; on: () => boolean }[] = [
  {
    label: "Ads and trackers",
    note: () =>
      listReady("easy_list") || listReady("easy_privacy")
        ? "Blocked with the EasyList and EasyPrivacy filter lists."
        : "Blocked with the EasyList and EasyPrivacy filter lists once they are downloaded, which starts now.",
    on: () => ui.settings.adBlocking && (listOn("easy_list") || listOn("easy_privacy")),
  },
  {
    label: "Known phishing sites",
    note: () => "Blocked with the Phishing URL Blocklist. Addresses are matched on this computer, never sent anywhere.",
    on: () => ui.settings.adBlocking && listOn("phishing_filter"),
  },
  {
    label: "Third-party cookies",
    note: () => "Blocked: the cookies of sites embedded in the page you visit are refused.",
    on: () => ui.settings.privacy.block_third_party_cookies,
  },
  {
    label: "Global Privacy Control",
    note: () => "Sent to every site, asking it not to sell or share your data.",
    on: () => ui.settings.privacy.gpc,
  },
  {
    label: "Tracking parameters",
    note: () =>
      ui.settings.privacy.strip_campaign
        ? "Removed from links to other sites, campaign parameters (utm_) included."
        : "Removed from links to other sites.",
    on: () => ui.settings.privacy.strip_tracking,
  },
  {
    label: "Chromium's background requests",
    note: () => "Component downloads from Google, network time queries and connections made ahead to sites are turned off.",
    on: () => !ui.settings.privacy.component_updates,
  },
  {
    label: "Scam protections",
    note: () =>
      "Warnings about addresses that imitate sites you use and about a saved password typed on another site; commands " +
      "that pages copy to run are removed, dialog floods stopped and disguised programs marked.",
    on: () => Object.values(ui.settings.scam).every(Boolean),
  },
];

function Summary() {
  return (
    <ul class="settings-card onboarding-protections">
      <For each={PROTECTIONS}>
        {(p) => (
          <li class="setting" classList={{ off: !p.on() }}>
            <span class="onboarding-mark" aria-hidden="true">
              <Show when={p.on()}>
                <CheckIcon />
              </Show>
            </span>
            <span class="setting-text">
              <span class="setting-label">{p.label}</span>
              <span class="setting-note">{p.on() ? p.note() : "Off."}</span>
            </span>
          </li>
        )}
      </For>
    </ul>
  );
}

interface Step {
  id: string;
  /** Its name in the progress bar. */
  name: string;
  title: string;
  lead: string;
  body?: () => JSX.Element;
  /** The forward button's label, when not "Next". */
  next?: () => string;
}

const STEPS: Step[] = [
  {
    id: "welcome",
    name: "Welcome",
    title: "Welcome",
    lead:
      "A browser built for two goals: low memory use with many open tabs, and hardening against programs that steal " +
      "passwords and cookies. A few steps set up the basics; each can be skipped and done later in Settings.",
    next: () => "Get started",
  },
  {
    id: "passwords",
    name: "Passwords",
    title: "Saved passwords",
    lead:
      "Logins you save are encrypted with a keyring, opened with a password, a security key or this computer's TPM. " +
      "A recovery code is made with it and shown once.",
    body: () => <Items keys={["passwords/unavailable", "passwords/message", "passwords/create", "passwords/keyring"]} />,
    next: () => (ui.passwords.created ? "Next" : "Not now"),
  },
  {
    id: "import",
    name: "Import",
    title: "Bring what you use from another browser",
    lead:
      "Bookmarks, passwords, open tabs, cookies and settings. Nothing is read until you review it. Passwords are saved " +
      "encrypted in Passwords & keys, set up in the previous step.",
    body: () => <Items keys={["import/import"]} />,
  },
  {
    id: "look",
    name: "Look",
    title: "Theme and layout",
    lead: "Every choice applies as you make it.",
    body: () => (
      <Items
        keys={[
          "appearance/themes",
          "appearance/theme",
          "appearance/accent",
          "appearance/layout-preview",
          "appearance/address-bar",
          "appearance/sidebar-side",
        ]}
      />
    ),
  },
  {
    id: "session",
    name: "Startup",
    title: "Tabs at start",
    lead: "Which tabs come back when the browser starts again.",
    body: () => <Items keys={["startup/restore-session", "startup/session-status"]} />,
  },
  {
    id: "protections",
    name: "Privacy",
    title: "Blocked by default",
    lead:
      "What the browser does for you without asking, and one choice that downloads code from another project. Each " +
      "of these can be changed in Settings, Privacy.",
    body: () => (
      <>
        <Summary />
        <Items keys={["privacy/scriptlets", "privacy/scriptlets-status"]} />
      </>
    ),
    next: () => "Start browsing",
  },
];

export function Onboarding() {
  const [index, setIndex] = createSignal(0);
  // Which way the steps move: forward slides the next one in from the end side.
  const [back, setBack] = createSignal(false);
  const step = createMemo(() => STEPS[index()] ?? STEPS[0]!);
  const last = () => index() === STEPS.length - 1;
  let primary!: HTMLButtonElement;
  const go = (to: number) => {
    if (to < 0 || to >= STEPS.length || to === index()) return;
    setBack(to < index());
    setIndex(to);
  };
  return (
    <div
      class="onboarding"
      role="dialog"
      aria-modal="true"
      aria-labelledby="onboarding-title"
      onKeyDown={(e) => {
        // Escape never ends the flow by accident: only Skip and the last step do.
        if (e.key === "Escape") e.preventDefault();
      }}
    >
      <header class="onboarding-bar">
        <ol class="onboarding-progress" aria-label="Steps">
          <For each={STEPS}>
            {(s, i) => (
              <li>
                <button
                  class="onboarding-dot"
                  classList={{ current: i() === index(), done: i() < index() }}
                  aria-current={i() === index() ? "step" : undefined}
                  aria-label={`${s.name}, step ${i() + 1} of ${STEPS.length}`}
                  title={s.name}
                  data-step={s.id}
                  onClick={() => go(i())}
                />
              </li>
            )}
          </For>
        </ol>
        <button class="button onboarding-skip" id="onboarding-skip" onClick={finish}>
          Skip
        </button>
      </header>
      <main class="onboarding-stage">
        <Show when={step()} keyed>
          {(s) => (
            <section class="onboarding-step" classList={{ back: back(), welcome: s.id === "welcome" }} data-step={s.id}>
              <h1
                id="onboarding-title"
                tabindex="-1"
                ref={(h) => {
                  // A step takes the keyboard at its title, so Tab walks into it; the
                  // welcome has it on its button, so Enter starts the flow (also when
                  // Back, which it disables, had it).
                  queueMicrotask(() => (s.id === "welcome" ? primary : h).focus({ preventScroll: true }));
                }}
              >
                {s.title}
              </h1>
              <p class="onboarding-lead">{s.lead}</p>
              <Show when={s.body}>{(body) => <div class="onboarding-body">{body()()}</div>}</Show>
            </section>
          )}
        </Show>
      </main>
      <footer class="onboarding-actions">
        <button class="button" id="onboarding-back" disabled={index() === 0} onClick={() => go(index() - 1)}>
          Back
        </button>
        <span class="onboarding-count" aria-hidden="true">
          {index() + 1} / {STEPS.length}
        </span>
        <button
          ref={primary}
          class="button primary"
          id="onboarding-next"
          onClick={() => (last() ? finish() : go(index() + 1))}
        >
          {step().next?.() ?? "Next"}
        </button>
      </footer>
      {/* The keyring step's password cards rise here, as they would in the sidebar. */}
      <PasswordSheetSlot />
    </div>
  );
}
