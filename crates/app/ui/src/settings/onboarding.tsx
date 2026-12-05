// The first-run flow: shown once, over the whole window, on a new profile (the browser
// opens the settings for it and records it as done when they close, see `show_settings`
// in shell/preferences.rs). One screen per step; every step is made of the settings'
// own items (registry.ts), so it changes exactly what the settings change, and each can
// be done later there. "Skip" ends it at once. Nothing is reported about it, not even
// whether it was skipped.

import { createMemo, createSignal, For, onCleanup, onMount, Show, type JSX } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import {
  ChipIcon,
  ClipboardIcon,
  DownloadIcon,
  EyeIcon,
  GlobeIcon,
  KeyIcon,
  LinkIcon,
  ShieldIcon,
  TokenIcon,
  WarningIcon,
} from "../components/icons";
import { HANDWRITING } from "./handwriting";
import { PasswordSheetSlot } from "../sheets/passwords";
import { Item } from "./items";
import { itemByKey, type SettingItem } from "./registry";

/** Ends the flow, finished or skipped alike: the browser shows the pages again. */
const finish = () => send({ cmd: "set_settings_open", open: false });

/**
 * The settings items registered under `keys` (`category/item`) that exist now, in a card,
 * or `bare` straight on the photo.
 */
function Items(props: { keys: string[]; bare?: boolean }) {
  const items = createMemo(() =>
    props.keys.flatMap((key) => {
      const item = itemByKey(key);
      return item ? [{ key, item }] : [];
    }),
  );
  return (
    <div class={props.bare ? "onboarding-bare" : "settings-card"}>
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

/** The ways a keyring opens (Passwords & keys), so the step says what it sets up. */
const METHODS: { label: string; note: string; icon: () => JSX.Element }[] = [
  { label: "A password", note: "Typed when the keyring is locked", icon: () => <KeyIcon /> },
  { label: "A security key", note: "A FIDO2 key that you touch", icon: () => <TokenIcon /> },
  { label: "This computer's TPM", note: "Opened with a PIN on this computer", icon: () => <ChipIcon /> },
];

function Methods() {
  return (
    <ul class="settings-card onboarding-methods">
      <For each={METHODS}>
        {(m) => (
          <li class="setting">
            <span class="onboarding-icon" aria-hidden="true">
              {m.icon()}
            </span>
            <span class="setting-text">
              <span class="setting-label">{m.label}</span>
              <span class="setting-note">{m.note}</span>
            </span>
          </li>
        )}
      </For>
    </ul>
  );
}

/**
 * What is blocked or turned off now, read from the browser's state, in the words of the
 * privacy settings (docs/privacy.md, "Defaults"); nothing here changes it.
 */
const PROTECTIONS: { label: string; icon: () => JSX.Element; note: () => string; on: () => boolean }[] = [
  {
    label: "Ads and trackers",
    icon: () => <ShieldIcon />,
    note: () =>
      listReady("easy_list") || listReady("easy_privacy")
        ? "EasyList and EasyPrivacy filter lists"
        : "EasyList and EasyPrivacy, downloading now",
    on: () => ui.settings.adBlocking && (listOn("easy_list") || listOn("easy_privacy")),
  },
  {
    label: "Known phishing sites",
    icon: () => <WarningIcon />,
    note: () => "Matched on this computer, never sent anywhere",
    on: () => ui.settings.adBlocking && listOn("phishing_filter"),
  },
  {
    label: "Third-party cookies",
    icon: () => <GlobeIcon />,
    note: () => "Refused for sites embedded in a page",
    on: () => ui.settings.privacy.block_third_party_cookies,
  },
  {
    label: "Global Privacy Control",
    icon: () => <EyeIcon />,
    note: () => "Asks every site not to sell or share your data",
    on: () => ui.settings.privacy.gpc,
  },
  {
    label: "Tracking parameters",
    icon: () => <LinkIcon />,
    note: () =>
      ui.settings.privacy.strip_campaign
        ? "Removed from links, utm_ campaign tags included"
        : "Removed from links to other sites",
    on: () => ui.settings.privacy.strip_tracking,
  },
  {
    label: "Chromium's background requests",
    icon: () => <DownloadIcon />,
    note: () => "No component downloads, time queries or preconnections",
    on: () => !ui.settings.privacy.component_updates,
  },
  {
    label: "Scam protections",
    icon: () => <ClipboardIcon />,
    note: () => "Look-alike addresses, reused passwords, pasted commands",
    on: () => Object.values(ui.settings.scam).every(Boolean),
  },
];

/** The protections side by side, each with its sign; one that is off says so, dimmed. */
function Summary() {
  return (
    <ul class="settings-card onboarding-protections">
      <For each={PROTECTIONS}>
        {(p) => (
          <li class="setting" classList={{ off: !p.on() }}>
            <span class="onboarding-icon" aria-hidden="true">
              {p.icon()}
            </span>
            <span class="setting-text">
              <span class="setting-label">{p.label}</span>
              <span class="setting-note">{p.on() ? p.note() : "Off"}</span>
            </span>
          </li>
        )}
      </For>
    </ul>
  );
}

/** How fast the pen moves, in the font's units (2048 to the em) per second. */
const PEN_SPEED = 8500;
/** Font units the CSS font size of `.onboarding-written` stands for: its words' top to baseline. */
const EM_UNITS = 1500;
let writtenCount = 0;

/** How long the pen takes over a stroke of `length` font units, in milliseconds. */
const strokeMs = (length: number) => Math.max((length / PEN_SPEED) * 1000, 60);

/** The pause while the pen is lifted and moved to where the next stroke starts. */
const LIFT_MS = 45;

/**
 * The longest a word takes to write, in milliseconds: a long word ("passwords") is
 * written faster than the hand's pace, so a step's heading is never still moving well
 * after the step is ready to be used.
 */
const MAX_WRITING_MS = 2400;

/** How long writing `word` takes at the hand's pace, in milliseconds. */
const handMs = (word: string) =>
  HANDWRITING[word]!.strokes.reduce((ms, s) => ms + (s.lift ? LIFT_MS : 0) + strokeMs(s.length), 0);

/** The factor `word`'s pauses and strokes are scaled by: at most 1, to fit `MAX_WRITING_MS`. */
const pace = (word: string) => Math.min(1, MAX_WRITING_MS / handMs(word));

/** How long writing `word` takes, in milliseconds. */
const writingMs = (word: string) => handMs(word) * pace(word);

/**
 * A word written by hand (handwriting.ts): its outline is uncovered along the pen's
 * strokes, one after the other, at the speed of a hand (faster for a long word, see
 * `MAX_WRITING_MS`). The strokes are animated
 * through the Web Animations API, which needs no style attribute; when the last one
 * ends the mask goes, so whatever the strokes missed shows too. With reduced motion
 * the word is simply there.
 */
function Written(props: { word: string; class?: string; delay?: number }) {
  const hand = HANDWRITING[props.word]!;
  const id = `written-${++writtenCount}`;
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const [done, setDone] = createSignal(still);
  const pens: SVGPathElement[] = [];
  onMount(() => {
    if (still) return;
    let delay = props.delay ?? 0;
    const scale = pace(props.word);
    hand.strokes.forEach((stroke, i) => {
      if (stroke.lift) delay += LIFT_MS * scale;
      const duration = strokeMs(stroke.length) * scale;
      // An even pace along the stroke, as a hand keeps; only the word's first stroke
      // starts gently and its last one comes to rest.
      const easing = i === 0 ? "ease-in" : i === hand.strokes.length - 1 ? "ease-out" : "linear";
      pens[i]!.animate([{ strokeDashoffset: 1 }, { strokeDashoffset: 0 }], {
        duration,
        delay,
        fill: "forwards",
        easing,
      });
      delay += duration;
    });
    // A timer rather than the last animation's promise: the mask must go even when an
    // animation is cancelled or never runs (a hidden view draws no frames).
    const timer = setTimeout(() => setDone(true), delay + 80);
    onCleanup(() => clearTimeout(timer));
  });
  return (
    <svg
      class={`onboarding-written ${props.class ?? ""}`}
      viewBox={hand.viewBox}
      height={`${Number(hand.viewBox.split(" ")[3]) / EM_UNITS}em`}
      aria-hidden="true"
    >
      <Show when={!still}>
        <mask id={id} maskUnits="userSpaceOnUse" x="-1000" y="-3000" width="99999" height="6000">
          <For each={hand.strokes}>
            {(stroke, i) => (
              <path
                ref={(el) => (pens[i()] = el)}
                d={stroke.d}
                class="onboarding-pen"
                pathLength="1"
                stroke-dasharray="1"
                stroke-dashoffset="1"
              />
            )}
          </For>
        </mask>
      </Show>
      <path d={hand.outline} class="onboarding-ink" mask={done() ? undefined : `url(#${id})`} />
    </svg>
  );
}

interface Step {
  id: string;
  /** Its name in the progress bar. */
  name: string;
  title: string;
  /** Drawn in the title's place; the title then only names the step to assistive
      technology. */
  heading?: () => JSX.Element;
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
    heading: () => <Written word="welcome" />,
    lead: "Let's set up a few things. Each one can wait until later, in Settings.",
    next: () => "Get started",
  },
  {
    id: "passwords",
    name: "Passwords",
    title: "Saved passwords",
    heading: () => <Written word="passwords" class="step" />,
    lead:
      "Logins you save are encrypted with a keyring, opened with a password, a security key or this computer's TPM. " +
      "A recovery code is made with it and shown once.",
    body: () => (
      <>
        <Items keys={["passwords/unavailable", "passwords/message", "passwords/create", "passwords/keyring"]} />
        <Show when={!ui.passwords.created}>
          <Methods />
        </Show>
      </>
    ),
    next: () => (ui.passwords.created ? "Next" : "Not now"),
  },
  {
    id: "import",
    name: "Import",
    title: "Bring what you use from another browser",
    heading: () => <Written word="import" class="step" />,
    lead:
      "Bookmarks, passwords, open tabs, cookies and settings. Nothing is read until you review it. Passwords are saved " +
      "encrypted in Passwords & keys, set up in the previous step.",
    body: () => <Items keys={["import/import"]} />,
  },
  {
    id: "look",
    name: "Look",
    title: "Theme and layout",
    heading: () => <Written word="look" class="step" />,
    lead: "Every choice applies as you make it.",
    // The themes stand on the photo, large; the choices that refine them share a card.
    body: () => (
      <>
        <div class="onboarding-gallery">
          <Items keys={["appearance/themes"]} bare />
        </div>
        <Items
          keys={[
            "appearance/theme",
            "appearance/accent",
            "appearance/address-bar",
            "appearance/sidebar-side",
            "appearance/new-tab-position",
          ]}
        />
      </>
    ),
  },
  {
    id: "session",
    name: "Startup",
    title: "Tabs at start",
    heading: () => <Written word="startup" class="step" />,
    lead: "Which tabs come back when the browser starts again.",
    body: () => <Items keys={["startup/restore-session", "startup/session-status"]} />,
  },
  {
    id: "protections",
    name: "Privacy",
    title: "Blocked by default",
    heading: () => <Written word="privacy" class="step" />,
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

/**
 * The way out after the last step: the step fades out of focus, the welcome's photo
 * comes back, "enjoy" is written over it, and the card opens out into the browser.
 * Skip ends the flow at once; so does everything with reduced motion.
 */
const FAREWELL_IN_MS = 450;
const FAREWELL_HOLD_MS = 650;
const FAREWELL_OUT_MS = 650;

export function Onboarding() {
  const [index, setIndex] = createSignal(0);
  const [leaving, setLeaving] = createSignal<"" | "writing" | "gone">("");
  const timers: ReturnType<typeof setTimeout>[] = [];
  onCleanup(() => timers.forEach(clearTimeout));
  const farewell = () => {
    if (leaving()) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return finish();
    setLeaving("writing");
    const written = FAREWELL_IN_MS + writingMs("enjoy") + FAREWELL_HOLD_MS;
    timers.push(setTimeout(() => setLeaving("gone"), written));
    timers.push(setTimeout(finish, written + FAREWELL_OUT_MS));
  };
  const step = createMemo(() => STEPS[index()] ?? STEPS[0]!);
  const last = () => index() === STEPS.length - 1;
  let primary!: HTMLButtonElement;
  const go = (to: number) => {
    if (to < 0 || to >= STEPS.length || to === index()) return;
    setIndex(to);
  };
  return (
    <div
      class="onboarding"
      classList={{ welcome: index() === 0 || leaving() !== "", leaving: leaving() !== "", gone: leaving() === "gone" }}
      inert={leaving() !== ""}
      role="dialog"
      aria-modal="true"
      aria-labelledby="onboarding-title"
      onKeyDown={(e) => {
        // Escape never ends the flow by accident: only Skip and the last step do.
        if (e.key === "Escape") e.preventDefault();
      }}
    >
      <main class="onboarding-stage">
        <Show when={step()} keyed>
          {(s) => (
            <section class="onboarding-step" classList={{ welcome: s.id === "welcome" }} data-step={s.id}>
              <h1
                id="onboarding-title"
                aria-label={s.heading ? s.title : undefined}
                tabindex="-1"
                ref={(h) => {
                  // A step takes the keyboard at its title, so Tab walks into it; the
                  // welcome has it on its button, so Enter starts the flow (also when
                  // Back, which it does not show, had it).
                  queueMicrotask(() => (s.id === "welcome" ? primary : h).focus({ preventScroll: true }));
                }}
              >
                <Show when={s.heading} fallback={s.title}>
                  {(heading) => heading()()}
                </Show>
              </h1>
              <p class="onboarding-lead">{s.lead}</p>
              <Show when={s.body}>{(body) => <div class="onboarding-body">{body()()}</div>}</Show>
            </section>
          )}
        </Show>
      </main>
      <Show when={leaving()}>
        <div class="onboarding-farewell" aria-live="polite" aria-label="Enjoy">
          <Written word="enjoy" delay={FAREWELL_IN_MS} />
        </div>
      </Show>
      {/* One bar under the step, as wide as the panel: Skip, where the flow is, and the
          way on. Its order is the order Tab walks it in. */}
      <footer class="onboarding-actions" classList={{ welcome: index() === 0 }}>
        <button class="button onboarding-skip" id="onboarding-skip" onClick={finish}>
          Skip
        </button>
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
        <div class="onboarding-way">
          {/* The welcome has nothing to go back to: only its button. */}
          <Show when={index() > 0}>
            <button class="button" id="onboarding-back" onClick={() => go(index() - 1)}>
              Back
            </button>
          </Show>
          <button
            ref={primary}
            class="button primary"
            id="onboarding-next"
            onClick={() => (last() ? farewell() : go(index() + 1))}
          >
            {step().next?.() ?? "Next"}
          </button>
        </div>
      </footer>
      {/* The keyring step's password cards rise here, as they would in the sidebar. */}
      <PasswordSheetSlot />
    </div>
  );
}
