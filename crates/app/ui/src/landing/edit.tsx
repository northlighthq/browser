// The edit bar: add widgets (built-in ones and plugins' widgets for the grid), choose
// a preset, the background, density, alignment and when animated backgrounds move,
// and whether this workspace has a page of its own. Every choice is a change the
// browser applies and answers with the new state.

import { For, Show, createSignal, type JSX } from "solid-js";
import type { LandingAlign } from "../bindings/LandingAlign";
import type { LandingAnimation } from "../bindings/LandingAnimation";
import type { LandingBackground } from "../bindings/LandingBackground";
import type { LandingDensity } from "../bindings/LandingDensity";
import type { LandingGradient } from "../bindings/LandingGradient";
import type { LandingKind } from "../bindings/LandingKind";
import type { LandingMotion } from "../bindings/LandingMotion";
import type { LandingPreset } from "../bindings/LandingPreset";
import { CheckIcon, PlusIcon } from "../components/icons";
import { act, change, chooseImage } from "./api";
import { stillBecause } from "./background";
import { KIND_NAMES, page, say, setEditing, show } from "./store";

/** Built-in widgets a board holds once at most. */
const ONCE: LandingKind[] = ["clock", "search", "favourites", "recent", "workspaces", "stats"];
const KINDS: LandingKind[] = [...ONCE, "notes", "todo"];
const PRESETS: [LandingPreset, string][] = [
  ["classic", "Classic"],
  ["minimal", "Minimal"],
  ["focus", "Focus"],
  ["dashboard", "Dashboard"],
];
const GRADIENTS: [LandingGradient, string][] = [
  ["dawn", "Dawn"],
  ["dusk", "Dusk"],
  ["mist", "Mist"],
];
const ANIMATIONS: [LandingAnimation, string][] = [
  ["drift", "Drift"],
  ["tide", "Tide"],
  ["glow", "Glow"],
];
const DENSITIES: [LandingDensity, string][] = [
  ["compact", "Compact"],
  ["comfortable", "Comfortable"],
  ["spacious", "Spacious"],
];
const ALIGNS: [LandingAlign, string][] = [
  ["centre", "Centred"],
  ["top", "Top"],
  ["start", "Left"],
];
const MOTIONS: [LandingMotion, string][] = [
  ["always", "Always"],
  ["on_mains", "When plugged in"],
  ["never", "Never"],
];

async function run(ask: () => Promise<Parameters<typeof show>[0]>) {
  try {
    show(await ask());
  } catch (e) {
    say((e as Error).message, true);
  }
}

/** One choice among a few, as a row of buttons; arrows move between them. */
function Choice<T extends string>(props: { label: string; options: [T, string][]; value: T | null; pick: (v: T) => void }) {
  return (
    <div class="choice" role="radiogroup" aria-label={props.label}>
      <For each={props.options}>
        {([value, name]) => (
          <button
            role="radio"
            aria-checked={props.value === value}
            tabindex={props.value === value || (props.value === null && value === props.options[0]?.[0]) ? 0 : -1}
            onClick={() => props.pick(value)}
            onKeyDown={(e) => {
              const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
              if (!step) return;
              e.preventDefault();
              const buttons = [...e.currentTarget.parentElement!.querySelectorAll<HTMLButtonElement>("button")];
              const next = buttons[(buttons.indexOf(e.currentTarget) + step + buttons.length) % buttons.length];
              next?.focus();
              next?.click();
            }}
          >
            {name}
          </button>
        )}
      </For>
    </div>
  );
}

function Row(props: { label: string; children: JSX.Element }) {
  return (
    <div class="edit-row">
      <span class="edit-label">{props.label}</span>
      {props.children}
    </div>
  );
}

function AddMenu(props: { close: () => void }) {
  const state = () => page.state!;
  const has = (kind: LandingKind) => state().board.widgets.some((w) => w.kind === kind);
  const add = (kind: LandingKind) => {
    props.close();
    void run(() => change({ op: "add", kind }));
  };
  return (
    <div class="add-menu" role="menu" aria-label="Add a widget">
      <For each={KINDS}>
        {(kind) => (
          <button role="menuitem" disabled={ONCE.includes(kind) && has(kind)} onClick={() => add(kind)}>
            <PlusIcon />
            <span>{KIND_NAMES[kind]}</span>
          </button>
        )}
      </For>
      <Show when={state().offers.length > 0}>
        <p class="add-group">From plugins</p>
        <For each={state().offers}>
          {(offer) => (
            <For each={offer.sizes}>
              {(size) => (
                <button
                  role="menuitem"
                  onClick={() => {
                    props.close();
                    void run(() => act({ do: "add_plugin", plugin: offer.plugin, widget: offer.widget, size }));
                  }}
                >
                  <PlusIcon />
                  <span>
                    {offer.title} <span class="add-meta">{offer.plugin_name}, {size}</span>
                  </span>
                </button>
              )}
            </For>
          )}
        </For>
      </Show>
    </div>
  );
}

export function EditBar(props: { closing: boolean }) {
  const state = () => page.state!;
  const [adding, setAdding] = createSignal(false);
  const bg = () => state().board.background;
  const setBackground = (background: LandingBackground) => void run(() => change({ op: "background", background }));
  const styleOf = (kind: "gradient" | "animated") => {
    const b = bg();
    return b.kind === kind ? b.style : null;
  };
  // The image's blur and dim, sent when the slider is let go.
  const adjust = (key: "blur" | "dim", value: number) => {
    const b = bg();
    if (b.kind !== "image") return;
    setBackground({ ...b, [key]: value });
  };
  return (
    <aside class="edit-bar" classList={{ closing: props.closing }} inert={props.closing} aria-label="Customize the new tab page">
      <div class="edit-head">
        <div class="add">
          <button class="primary" aria-expanded={adding()} onClick={() => setAdding(!adding())}>
            <PlusIcon />
            <span>Add widget</span>
          </button>
          <Show when={adding()}>
            <AddMenu close={() => setAdding(false)} />
          </Show>
        </div>
        <Choice label="Layout" options={PRESETS} value={null} pick={(preset) => void run(() => change({ op: "preset", preset }))} />
        <button class="done" onClick={() => setEditing(false)}>
          <CheckIcon />
          <span>Done</span>
        </button>
      </div>
      <Row label="Background">
        <Choice
          label="Background"
          options={[
            ["theme", "Theme"],
            ["gradient", "Gradient"],
            ["animated", "Animated"],
            ["photo", "Photo"],
            ["image", "Your image"],
          ]}
          value={bg().kind}
          pick={(kind) => {
            if (kind === "theme" || kind === "photo") setBackground({ kind });
            else if (kind === "gradient") setBackground({ kind, style: "dawn" });
            else if (kind === "animated") setBackground({ kind, style: "drift" });
            else void run(chooseImage);
          }}
        />
      </Row>
      <Show when={bg().kind === "gradient"}>
        <Row label="Gradient">
          <Choice label="Gradient" options={GRADIENTS} value={styleOf("gradient") as LandingGradient | null} pick={(style) => setBackground({ kind: "gradient", style })} />
        </Row>
      </Show>
      <Show when={bg().kind === "animated"}>
        <Row label="Animation">
          <Choice label="Animation" options={ANIMATIONS} value={styleOf("animated") as LandingAnimation | null} pick={(style) => setBackground({ kind: "animated", style })} />
        </Row>
        <Row label="Moves">
          <Choice label="When the background moves" options={MOTIONS} value={state().motion} pick={(motion) => void run(() => act({ do: "motion", motion }))} />
        </Row>
        <Show when={stillBecause(state().motion)}>{(why) => <p class="edit-note">{why()}</p>}</Show>
      </Show>
      <Show when={bg().kind === "image" && bg()}>
        {(b) => {
          const image = () => b() as Extract<LandingBackground, { kind: "image" }>;
          return (
            <>
              <Row label="Blur">
                <input type="range" min={0} max={40} value={image().blur} aria-label="Blur" onChange={(e) => adjust("blur", e.currentTarget.valueAsNumber)} />
              </Row>
              <Row label="Dim">
                <input type="range" min={0} max={80} value={image().dim} aria-label="Dim" onChange={(e) => adjust("dim", e.currentTarget.valueAsNumber)} />
              </Row>
              <Row label="">
                <button onClick={() => void run(chooseImage)}>Choose another image</button>
              </Row>
            </>
          );
        }}
      </Show>
      <Row label="Density">
        <Choice label="Density" options={DENSITIES} value={state().board.density} pick={(density) => void run(() => change({ op: "density", density }))} />
      </Row>
      <Row label="Alignment">
        <Choice label="Alignment" options={ALIGNS} value={state().board.align} pick={(align) => void run(() => change({ op: "align", align }))} />
      </Row>
      <Row label={`In ${state().workspace}`}>
        <label class="own">
          <input type="checkbox" checked={state().own} onChange={(e) => void run(() => act({ do: "own_board", own: e.currentTarget.checked }))} />
          <span>A page of its own</span>
        </label>
      </Row>
    </aside>
  );
}
