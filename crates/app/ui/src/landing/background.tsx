// What the page is drawn over: the theme's ground, a gradient from the theme's
// tokens, an animated background, the bundled photo, or the user's image with its
// blur and dim.
//
// Animated backgrounds change only `transform` and `opacity` of layers that are drawn
// once (styles/landing.css), which the compositor moves without painting. They stand
// still while the page is hidden, when the system asks for reduced motion, when the
// user chose so, and by default while the computer runs on battery, as far as the
// page can tell (the Battery Status API; without it, they move).

import { Match, Switch, createEffect, createSignal, onCleanup } from "solid-js";
import type { LandingBackground } from "../bindings/LandingBackground";
import type { LandingMotion } from "../bindings/LandingMotion";
import { PHOTO_URL, imageUrl } from "./api";

type Battery = EventTarget & { charging: boolean };

/** Whether the computer runs on battery: `null` while unknown. */
const [onBattery, setOnBattery] = createSignal<boolean | null>(null);
const nav = navigator as Navigator & { getBattery?: () => Promise<Battery> };
nav
  .getBattery?.()
  .then((battery) => {
    const update = () => setOnBattery(!battery.charging);
    update();
    battery.addEventListener("chargingchange", update);
  })
  // Chromium may offer no battery reading: the backgrounds then move (see above).
  .catch(() => setOnBattery(null));

const [hidden, setHidden] = createSignal(document.hidden);
document.addEventListener("visibilitychange", () => setHidden(document.hidden));

const reduce = matchMedia("(prefers-reduced-motion: reduce)");
const [reduced, setReduced] = createSignal(reduce.matches);
reduce.addEventListener("change", () => setReduced(reduce.matches));

/** Whether an animated background may move now. */
export function moving(motion: LandingMotion): boolean {
  if (hidden() || reduced() || motion === "never") return false;
  return motion === "always" || onBattery() !== true;
}

/** Why the background stands still, for the edit bar; `null` while it moves. */
export function stillBecause(motion: LandingMotion): string | null {
  if (reduced()) return "The system asks for reduced motion.";
  if (motion === "never") return null;
  if (motion === "on_mains" && onBattery() === true) return "Still while on battery.";
  return null;
}

export function Background(props: { background: LandingBackground; motion: LandingMotion }) {
  let image: HTMLDivElement | undefined;
  createEffect(() => {
    const bg = props.background;
    if (bg.kind !== "image" || !image) return;
    image.style.setProperty("--blur", `${bg.blur}px`);
    image.style.setProperty("--dim", `${bg.dim / 100}`);
  });
  createEffect(() => {
    document.body.toggleAttribute("data-moving", props.background.kind === "animated" && moving(props.motion));
  });
  onCleanup(() => document.body.removeAttribute("data-moving"));
  return (
    <div class="backdrop" data-kind={props.background.kind} aria-hidden="true">
      <Switch fallback={<div class="bg-theme" />}>
        <Match when={props.background.kind === "gradient" && props.background}>
          {(bg) => <div class="bg-gradient" data-style={(bg() as { style: string }).style} />}
        </Match>
        <Match when={props.background.kind === "animated" && props.background}>
          {(bg) => (
            <div class="bg-animated" data-style={(bg() as { style: string }).style}>
              <div class="layer a" />
              <div class="layer b" />
              <div class="layer c" />
            </div>
          )}
        </Match>
        <Match when={props.background.kind === "photo"}>
          <img class="bg-photo" alt="" src={PHOTO_URL} />
          <div class="scrim" />
        </Match>
        <Match when={props.background.kind === "image" && props.background}>
          {(bg) => (
            <div class="bg-image" ref={image}>
              <img alt="" src={imageUrl((bg() as { file: string }).file)} />
              <div class="scrim dim" />
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}
