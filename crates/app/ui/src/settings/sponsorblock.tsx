// SponsorBlock: whether segments of YouTube videos are looked up, what is done with
// each category (skip, a button, only the progress bar, nothing), the shortest segment
// acted on, the time saved, and what is sent and whose data it is
// (docs/adr/0055-sponsorblock.md). Self-contained: its rows and styles
// (styles/sponsorblock.css) are its own.

import { For, Show } from "solid-js";
import type { SponsorBlockBehaviour } from "../bindings/SponsorBlockBehaviour";
import type { SponsorBlockCategories } from "../bindings/SponsorBlockCategories";
import type { SponsorBlockChoices } from "../bindings/SponsorBlockChoices";
import { send } from "../app/bridge";
import { FileVideoIcon } from "../components/icons";
import { ui } from "../app/store";
import { registerCategory } from "./registry";

type Key = keyof SponsorBlockCategories;

/** Longest minimum duration; matches `sponsorblock::MAX_MIN_DURATION`. */
const MAX_MIN_DURATION = 30;

const choices = () => ui.settings.sponsorblock;
/** Changes some choices; the browser gets them all at once. */
const setChoices = (change: Partial<SponsorBlockChoices>) =>
  send({ cmd: "set_sponsor_block", sponsorblock: { ...choices(), ...change } });

type Option = { value: SponsorBlockBehaviour; label: string };
/** Segments with times: skipped (or muted), offered with a button, shown, or ignored. */
const SEGMENT: Option[] = [
  { value: "skip", label: "Skip" },
  { value: "button", label: "Button" },
  { value: "bar", label: "Bar only" },
  { value: "off", label: "Off" },
];
const HIGHLIGHT: Option[] = [
  { value: "skip", label: "Jump" },
  { value: "button", label: "Offer" },
  { value: "bar", label: "Bar only" },
  { value: "off", label: "Off" },
];
/** A whole video of the category: a label in the player, or nothing. */
const LABEL: Option[] = [
  { value: "bar", label: "Label" },
  { value: "off", label: "Off" },
];

/** The categories in the order the extension lists them: key, label, note, options. */
const CATEGORIES: [Key, string, string, Option[]][] = [
  ["sponsor", "Sponsor", "Paid promotions, paid referrals and direct ads", SEGMENT],
  ["selfpromo", "Self-promotion", "Merchandise, donations and the creator's other channels", SEGMENT],
  ["exclusive_access", "Exclusive access", "The whole video shows a product or service the creator was given", LABEL],
  ["interaction", "Interaction reminder", "Asking to like, subscribe or follow", SEGMENT],
  ["poi_highlight", "Highlight", "The part of the video most people look for", HIGHLIGHT],
  ["intro", "Intro", "Intro animations and pauses without content", SEGMENT],
  ["outro", "Endcards and credits", "Credits and end screens", SEGMENT],
  ["preview", "Preview and recap", "Clips of what is coming or was already shown", SEGMENT],
  ["hook", "Hook", "A teaser at the start meant to keep people watching", SEGMENT],
  ["filler", "Filler and tangents", "Asides and jokes not needed to follow the video", SEGMENT],
  ["music_offtopic", "Non-music section", "Talk and other parts of music videos that are not music", SEGMENT],
];

/** The option a stored behaviour shows as: a label category is on unless it is off. */
const shown = (options: Option[], value: SponsorBlockBehaviour) =>
  options.some((o) => o.value === value) ? value : value === "off" ? "off" : "bar";

function CategoryRow(props: { key: Key; label: string; note: string; options: Option[] }) {
  const value = () => shown(props.options, choices().categories[props.key]);
  const set = (value: SponsorBlockBehaviour) =>
    setChoices({ categories: { ...choices().categories, [props.key]: value } });
  return (
    <div class="setting sb-category" classList={{ "sb-dim": !choices().enabled || value() === "off" }} data-category={props.key}>
      <span class={`sb-swatch sb-${props.key}`} aria-hidden="true" />
      <span class="setting-text">
        <span class="setting-label">{props.label}</span>
        <span class="setting-note">{props.note}</span>
      </span>
      <div class="segmented" role="radiogroup" aria-label={props.label}>
        <For each={props.options}>
          {(o) => (
            <button
              class="segment"
              classList={{ selected: value() === o.value }}
              role="radio"
              aria-checked={value() === o.value}
              onClick={() => set(o.value)}
            >
              {o.label}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}

/** "1 h 12 min", "5 min 45 s", "45 s". */
export function duration(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (h > 0) return `${h} h ${m} min`;
  if (m > 0) return `${m} min ${s % 60} s`;
  return `${s} s`;
}

function Saved() {
  const stats = () => ui.settings.sponsorblockStats;
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">
          <Show when={stats().skipped > 0} fallback="Nothing skipped yet">
            {duration(stats().saved)} saved in {stats().skipped} {stats().skipped === 1 ? "segment" : "segments"}
          </Show>
        </span>
        <span class="setting-note">Counted on this device only: two numbers, nothing about which videos. Private tabs are not counted</span>
      </span>
      <button class="button" disabled={stats().skipped === 0} onClick={() => send({ cmd: "reset_sponsor_block_stats" })}>
        Reset
      </button>
    </div>
  );
}

function Legend() {
  return (
    <div class="setting sb-legend">
      <span class="setting-text">
        <span class="setting-note">
          <b>Skip</b> jumps over the segment (or mutes it, for segments marked as mute) and shows a notice with Undo in the
          player. <b>Button</b> shows a Skip button in the player while the segment plays. <b>Bar only</b> draws it on the
          progress bar. Press Enter while a notice shows to use its button.
        </span>
      </span>
    </div>
  );
}

function About() {
  return (
    <div class="setting column sb-about">
      <span class="setting-text">
        <span class="setting-label">What is sent</span>
        <span class="setting-note">
          While a YouTube video is open, the browser asks sponsor.ajay.app for the segments of every video whose id has a
          SHA-256 hash starting with the same 5 hexadecimal characters as this one, a few dozen videos at most, and picks
          this video's segments itself. Nothing else is sent: not the video's id or address, no cookies, no account,
          Referer or Origin. Answers are kept in memory only, apart for each private session and container. While
          SponsorBlock is off, nothing is sent.
        </span>
      </span>
      <span class="setting-text">
        <span class="setting-label">Segment data from SponsorBlock, sponsor.ajay.app, CC BY-NC-SA 4.0</span>
        <span class="setting-note">Marked by its community. This browser only reads it: it never submits or votes</span>
      </span>
    </div>
  );
}

registerCategory({
  id: "sponsorblock",
  title: "SponsorBlock",
  description: "Skip sponsors and other segments of YouTube videos, marked by the SponsorBlock community.",
  icon: () => <FileVideoIcon size={16} />,
  // Next to Ad blocking (30), before Security (35).
  order: 32,
  sections: () => [
    {
      items: [
        {
          kind: "toggle",
          id: "enabled",
          label: "Use SponsorBlock on YouTube",
          note: "Looks up the segments of each YouTube video you open by 5 characters of a hash of its id",
          value: () => choices().enabled,
          default: () => ui.defaults?.sponsorblock.enabled,
          set: (enabled) => setChoices({ enabled }),
        },
        { kind: "custom", id: "saved", label: "Time saved", render: () => <Saved /> },
      ],
    },
    {
      title: "Segments",
      items: [
        { kind: "custom", id: "legend", label: "What each choice does", render: () => <Legend /> },
        ...CATEGORIES.map(([key, label, note, options]) => ({
          kind: "custom" as const,
          id: key,
          label,
          render: () => <CategoryRow key={key} label={label} note={note} options={options} />,
        })),
        {
          kind: "range",
          id: "min-duration",
          label: "Shortest segment to skip",
          note: "Shorter segments are only drawn on the progress bar",
          min: 0,
          max: MAX_MIN_DURATION,
          step: 1,
          format: (s) => (s === 0 ? "Any length" : `${s} s`),
          value: () => choices().min_duration,
          default: () => ui.defaults?.sponsorblock.min_duration,
          set: (s) => setChoices({ min_duration: Math.max(0, Math.min(MAX_MIN_DURATION, Math.round(s))) }),
        },
      ],
    },
    {
      title: "Privacy and data",
      items: [{ kind: "custom", id: "about", label: "What is sent", render: () => <About /> }],
    },
  ],
});
