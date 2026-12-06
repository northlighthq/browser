// The anatomy every notice shares, wherever it is placed: a symbol in a tinted tile, a
// title with an optional line under it, a dismiss button when it can be dismissed, the
// body, then the actions, the main one last. The tone says how serious it is: danger
// for security warnings and failures that cost data, accent for questions, neutral for
// the rest.
//
// Notices leave with an animation: when one is taken away, `leaveWithGhost` leaves an
// inert copy in its place that fades out, so the real element goes at once and nothing
// waits for the animation (a new notice in the same place can enter meanwhile).

import { onCleanup, onMount, Show, type JSX } from "solid-js";
import { CloseIcon } from "../components/icons";

export type Tone = "neutral" | "accent" | "danger";

const reduced = matchMedia("(prefers-reduced-motion: reduce)");

/**
 * When the component that owns `el` is cleaned up, leaves an inert copy of `el` in its
 * place running `frames` for `ms`, then removes the copy. With reduced motion the copy
 * only fades.
 */
export function leaveWithGhost(el: () => HTMLElement | undefined, frames: Keyframe[], ms: number) {
  onCleanup(() => {
    const real = el();
    if (!real?.isConnected || !real.parentNode) return;
    const ghost = real.cloneNode(true) as HTMLElement;
    ghost.classList.add("leaving");
    ghost.setAttribute("aria-hidden", "true");
    ghost.inert = true;
    ghost.removeAttribute("id");
    real.parentNode.insertBefore(ghost, real);
    const motion = reduced.matches ? [{ opacity: 1 }, { opacity: 0 }] : frames;
    const animation = ghost.animate(motion, { duration: reduced.matches ? 120 : ms, easing: "cubic-bezier(0.4, 0, 1, 1)", fill: "forwards" });
    animation.onfinish = () => ghost.remove();
    animation.oncancel = () => ghost.remove();
  });
}

/** The head of a notice: its symbol, title, the line under it, and a dismiss button. */
export function NoticeHead(props: {
  icon: JSX.Element;
  tone?: Tone | undefined;
  title: string;
  sub?: string | undefined;
  onClose?: (() => void) | undefined;
  closeLabel?: string | undefined;
}) {
  return (
    <div class="notice-head">
      <span class="notice-icon" classList={{ danger: props.tone === "danger", accent: props.tone === "accent" }} aria-hidden="true">
        {props.icon}
      </span>
      <div class="notice-heading">
        <div class="notice-title">{props.title}</div>
        <Show when={props.sub}>{(sub) => <div class="notice-sub">{sub()}</div>}</Show>
      </div>
      <Show when={props.onClose}>
        {(close) => (
          <button class="icon small notice-close" title={props.closeLabel ?? "Dismiss"} aria-label={props.closeLabel ?? "Dismiss"} onClick={() => close()()}>
            <CloseIcon size={12} />
          </button>
        )}
      </Show>
    </div>
  );
}

/**
 * A notice's frame. `focus` takes the keyboard when it appears (a question about the
 * page, which the user answers next); other notices never take it. `onEscape` runs on
 * Escape while the keyboard is in the notice.
 */
export function NoticeCard(props: {
  class: string;
  tone?: Tone | undefined;
  role: "alertdialog" | "dialog" | "status" | "alert";
  label: string;
  focus?: boolean;
  onEscape?: (() => void) | undefined;
  data?: string | undefined;
  children: JSX.Element;
}) {
  let el!: HTMLElement;
  onMount(() => {
    if (!props.focus) return;
    queueMicrotask(() => el.querySelector<HTMLElement>("input:not([disabled]), .button.primary:not([disabled])")?.focus({ preventScroll: true }));
  });
  return (
    <section
      ref={el}
      class={`notice ${props.class}`}
      classList={{ danger: props.tone === "danger", accent: props.tone === "accent" }}
      role={props.role}
      aria-label={props.label}
      data-plugin={props.data}
      tabindex="-1"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !props.onEscape) return;
        e.preventDefault();
        e.stopPropagation();
        props.onEscape();
      }}
    >
      {props.children}
    </section>
  );
}

/** A notice's text, kept as written (the browser's or a plugin's, never HTML). */
export function NoticeText(props: { children: JSX.Element; error?: boolean }) {
  return (
    <p class="notice-text" classList={{ error: props.error }}>
      {props.children}
    </p>
  );
}

/** A notice's buttons, the main one last; `more` says how many notices wait behind it. */
export function NoticeActions(props: { children?: JSX.Element; stacked?: boolean; more?: number | undefined }) {
  return (
    <div class="notice-actions" classList={{ stacked: props.stacked }}>
      <Show when={props.more}>{(more) => <span class="notice-more">{more()} more</span>}</Show>
      {props.children}
    </div>
  );
}
