// The places notices are drawn in the sidebar, in the order the browser arranged them
// (`ui.noticeOrder`, see `notices::arrange` in the browser):
//
// - the page: a card hanging from the address bar (from the top of the sidebar when the
//   address bar is elsewhere), for questions and warnings about the active tab's page;
//   the password cards wait here too, behind them. It takes the keyboard, since the
//   user answers it next.
// - the tray: a stack rising over the footer for the browser's own messages. Only the first is
//   drawn whole; up to two edges behind it say more wait, and dismissing it brings the
//   next forward. It never takes the keyboard, except for the question about a link
//   another program handed over, which the user is waiting to answer.
//
// They float over the tab list and never move it. In the compact sidebar a page or tray
// notice keeps the sidebar peeking wide until it is answered (peek.ts), instead of
// turning the compact sidebar off.

import { createEffect, createMemo, For, onCleanup, onMount, Show, untrack } from "solid-js";
import { placed, ui } from "../app/store";
import { PasswordSheetSlot, sheetCard } from "../sheets/passwords";
import type { NoticeSlot } from "../bindings/NoticeSlot";
import {
  BrowserNotice,
  ClearToast,
  CrashLoopNotice,
  LockedSavesNotice,
  PluginNotice,
  PluginsWaitingNotice,
  ProgramLinkNotice,
  PromptNotice,
  RestoreNotice,
  SessionNotice,
  UpdateNotice,
  UpdateStaleNotice,
  WarningNotice,
} from "./bodies";
import { MOTION } from "../app/motion";
import { leaveWithGhost } from "./card";
import { InstallSheet, RestartSheet } from "../sheets/install";
import { CaretQuestion, caretAsked } from "../sheets/caret";
import { WebAuthnNotice } from "./webauthn";

/** A slot's identity: a new prompt, warning or message is a new card, which enters anew. */
function keyOf(slot: NoticeSlot): string {
  switch (slot.kind) {
    case "prompt":
      return `prompt:${ui.prompt?.id ?? ""}`;
    case "web_authn":
      return `web_authn:${ui.webauthn?.request ?? ""}`;
    case "warning":
      return `warning:${ui.warning?.id ?? ""}`;
    case "container_restore":
      return `container_restore:${ui.restoreOffer?.container ?? ""}`;
    case "program_link":
      return `program_link:${ui.programLink?.id ?? ""}`;
    default:
      return `${slot.kind}:${slot.id ?? ""}`;
  }
}

const slotsIn = (placement: NoticeSlot["placement"]) => ui.noticeOrder.filter((s) => s.placement === placement);

/** A page or tray notice is waiting (the compact sidebar peeks while one is). */
export const noticeWaiting = () =>
  caretAsked() ||
  ui.noticeOrder.some((slot) => slot.placement !== "toast") || (sheetCard() !== null && !ui.settingsOpen);

/** The card for `slot`, or nothing when what it names is gone. */
function Body(props: { slot: NoticeSlot; more?: number | undefined }) {
  const notice = () => ui.notices.find((n) => n.id === props.slot.id);
  const plugin = () => ui.pluginNotices.find((n) => n.id === props.slot.id);
  switch (props.slot.kind) {
    case "prompt":
      return <Show when={ui.prompt}>{(p) => <PromptNotice prompt={p()} />}</Show>;
    case "web_authn":
      return <Show when={ui.webauthn}>{(w) => <WebAuthnNotice w={w()} />}</Show>;
    case "warning":
      return <Show when={ui.warning}>{(w) => <WarningNotice warning={w()} />}</Show>;
    case "notice":
      return <Show when={notice()}>{(n) => <BrowserNotice notice={n()} more={props.more} />}</Show>;
    case "crash_loop":
      return <Show when={ui.sessionRestore.crashLoop}>{(f) => <CrashLoopNotice failures={f()} more={props.more} />}</Show>;
    case "session_offer":
      return <Show when={ui.sessionRestore.offer}>{(o) => <SessionNotice offer={o()} more={props.more} />}</Show>;
    case "container_restore":
      return <Show when={ui.restoreOffer}>{(o) => <RestoreNotice offer={o()} more={props.more} />}</Show>;
    case "plugins_waiting":
      return <Show when={ui.pluginsWaiting.length > 0 && ui.pluginsWaiting}>{(n) => <PluginsWaitingNotice names={n()} more={props.more} />}</Show>;
    case "locked_saves":
      return <Show when={ui.lockedSaves}>{(s) => <LockedSavesNotice saves={s()} more={props.more} />}</Show>;
    case "update":
      return <Show when={ui.update}>{(u) => <UpdateNotice update={u()} more={props.more} />}</Show>;
    case "update_stale":
      return <Show when={ui.updateStale}>{(s) => <UpdateStaleNotice stale={s()} more={props.more} />}</Show>;
    case "install_offer":
      return <Show when={ui.installOffer}>{(o) => <InstallSheet offer={o()} more={props.more} />}</Show>;
    case "restart_update":
      return <Show when={ui.restartUpdate}>{(r) => <RestartSheet restart={r()} more={props.more} />}</Show>;
    case "plugin_notice":
      return <Show when={plugin()}>{(n) => <PluginNotice notice={n()} more={props.more} />}</Show>;
    case "clear_notice":
      return <Show when={ui.clearNotice}>{(n) => <ClearToast notice={n()} />}</Show>;
    case "program_link":
      return <Show when={ui.programLink}>{(l) => <ProgramLinkNotice link={l()} more={props.more} />}</Show>;
  }
}

/**
 * Keeps `--notice-top` and `--notice-bottom` on the page's root: where the page card
 * hangs (under the address bar when it is in the sidebar) and how far above the
 * window's bottom the tray sits (above the footer).
 */
function trackAnchors() {
  const root = document.documentElement;
  const measure = () => {
    const address = placed("sidebar", "omnibox") ? document.querySelector(".omnibox-wrap") : null;
    const top = address ? address.getBoundingClientRect().bottom : 0;
    const footer = document.querySelector(".footer");
    const bottom = footer ? window.innerHeight - footer.getBoundingClientRect().top : 0;
    root.style.setProperty("--notice-top", `${Math.round(top)}px`);
    root.style.setProperty("--notice-bottom", `${Math.round(bottom)}px`);
  };
  const resize = new ResizeObserver(measure);
  resize.observe(document.body);
  onMount(() => {
    for (const selector of [".omnibox-wrap", ".footer"]) {
      const el = document.querySelector(selector);
      if (el) resize.observe(el);
    }
    measure();
  });
  createEffect(() => {
    void placed("sidebar", "omnibox");
    void ui.compact;
    void ui.settings.density;
    queueMicrotask(measure);
  });
  onCleanup(() => resize.disconnect());
}

/** The page's place: its first notice, else a password card the browser asked for. */
function PageNotices() {
  const first = createMemo(() => slotsIn("page")[0] ?? null);
  const key = createMemo(() => (first() ? keyOf(first()!) : null));
  return (
    <div class="notice-region notice-page" classList={{ anchored: placed("sidebar", "omnibox") }}>
      {/* F7's question comes first: it was just asked for, and takes the keyboard. */}
      <Show when={!caretAsked()} fallback={<CaretQuestion />}>
        <Show when={key()} keyed>
          {(k) => <PageCard slot={first()!} k={k} />}
        </Show>
        <Show when={!key() && !ui.settingsOpen}>
          <PasswordSheetSlot />
        </Show>
      </Show>
    </div>
  );
}

/** A card that comes while the sidebar is compact waits for it to widen (it peeks for
 *  the card, `holdPeekWhile`) before its own entrance plays. */
const afterWiden = () => ui.compact && !ui.sidebarPeek && !ui.settingsOpen;

function PageCard(props: { slot: NoticeSlot; k: string }) {
  let el: HTMLDivElement | undefined;
  leaveWithGhost(() => el, [{ opacity: 1, transform: "none" }, { opacity: 0, transform: "translateY(-6px) scale(0.98)" }], 150);
  return (
    <div ref={el} class="notice-frame" classList={{ "after-widen": untrack(afterWiden) }} data-key={props.k}>
      <Body slot={props.slot} />
    </div>
  );
}

/** The tray: the first of its notices in front, edges behind it for the others. */
function TrayNotices() {
  const slots = createMemo(() => slotsIn("tray"));
  const key = createMemo(() => (slots()[0] ? keyOf(slots()[0]!) : null));
  // A card that replaces a dismissed one comes forward from behind it; the first one
  // after an empty tray rises from below.
  let before: string | null = null;
  const promoted = createMemo(() => {
    const now = key();
    const forward = before !== null && now !== null && now !== before;
    before = now;
    return forward;
  });
  return (
    <div class="notice-region notice-tray" aria-live="polite">
      <Show when={key()} keyed>
        {(k) => <TrayCard slot={slots()[0]!} k={k} behind={Math.min(2, slots().length - 1)} more={slots().length - 1} promoted={promoted()} />}
      </Show>
      <For each={slotsIn("toast")}>{(slot) => <Body slot={slot} />}</For>
    </div>
  );
}

function TrayCard(props: { slot: NoticeSlot; k: string; behind: number; more: number; promoted: boolean }) {
  let el: HTMLDivElement | undefined;
  // A dismissed card goes back down into the footer it rose from.
  leaveWithGhost(() => el, [{ opacity: 1, transform: "none" }, { opacity: 1, offset: 0.6 }, { opacity: 0, transform: "translateY(calc(100% + 24px))" }], MOTION.enter);
  return (
    <div
      ref={el}
      class="notice-stack"
      classList={{ "behind-1": props.behind >= 1, "behind-2": props.behind >= 2, promoted: props.promoted, "after-widen": untrack(afterWiden) }}
      data-key={props.k}
    >
      <Body slot={props.slot} more={props.more} />
    </div>
  );
}

/** Every notice place of the sidebar. */
export function NoticeHost() {
  trackAnchors();
  return (
    <>
      <PageNotices />
      <TrayNotices />
    </>
  );
}
