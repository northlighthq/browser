// The open password card, drawn on the surface over the window like the site cards.

import { createEffect, Match, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { UiCard } from "../bindings/UiCard";
import { send } from "../bridge";
import { current, visible } from "../surface";
import { act, card, type Card, closing } from "./state";
import { VaultBody } from "./vault";
import { SaveBody } from "./save";
import { DropdownBody } from "./dropdown";

const vaultOf = (b: UiCard) => (b.card === "vault" ? b : null);
const saveOf = (b: UiCard) => (b.card === "save" ? b : null);
const dropdownOf = (b: UiCard) => (b.card === "dropdown" ? b : null);

/** The open password card, drawn on the surface; mounted once in its document. */
export function PasswordLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window & typeof globalThis;
  let el: HTMLDivElement | undefined;
  let observer: ResizeObserver | undefined;
  let reported = "";
  const layout = () => {
    const c = untrack(card);
    if (!el || !c || untrack(closing)) return;
    const size: [number, number] = [el.offsetWidth, el.offsetHeight];
    const key = `${c.token}:${size.join("x")}`;
    if (key === reported) return;
    reported = key;
    send({ cmd: "layout_password_card", token: c.token, size });
  };
  createEffect(() => {
    const use = current();
    const c = card();
    if (!el || !use || !c || use.token !== c.token) return;
    const at = use.panels[0];
    if (!at) return;
    el.style.setProperty("--menu-x", `${at.x}px`);
    el.style.setProperty("--menu-y", `${at.y}px`);
  });
  // Cards take the keyboard; the dropdown leaves it in the page's field.
  createEffect(() => {
    const c = card();
    if (visible() && c && c.body.card !== "dropdown" && current()?.token === c.token) {
      // A text field or the main button; never a method row, which would look chosen.
      const field = el?.querySelector<HTMLElement>("input, .button.primary");
      (field ?? el)?.focus({ preventScroll: true });
    }
  });
  const onKey = (e: KeyboardEvent) => {
    const c = untrack(card);
    if (e.key === "Escape" && c && !untrack(closing) && c.body.card !== "dropdown") {
      e.preventDefault();
      e.stopPropagation();
      act(c.token, { do: c.body.card === "save" ? "not_now" : "cancel" });
    }
  };
  doc.addEventListener("keydown", onKey, true);
  onCleanup(() => doc.removeEventListener("keydown", onKey, true));

  const Body = (p: { c: Card }) => {
    onMount(() => {
      queueMicrotask(layout);
      observer = new win.ResizeObserver(layout);
      if (el) observer.observe(el);
    });
    onCleanup(() => observer?.disconnect());
    createEffect(() => {
      void p.c.body;
      queueMicrotask(layout);
    });
    const dropdown = () => p.c.body.card === "dropdown";
    // CSSOM properties are allowed by the page's Content-Security-Policy.
    createEffect(() => {
      const body = p.c.body;
      if (el && body.card === "dropdown") el.style.setProperty("--field-width", `${Math.max(240, body.field[2])}px`);
    });
    return (
      <div
        ref={el}
        class="password-card"
        classList={{
          dropdown: dropdown(),
          placed: current()?.token === p.c.token,
          closing: closing(),
        }}
        role={dropdown() ? "presentation" : "dialog"}
        tabindex="-1"
        aria-label={p.c.body.card === "save" ? "Save password" : p.c.body.card === "dropdown" ? "Saved logins" : "Key vault"}
      >
        <Switch>
          <Match when={vaultOf(p.c.body)}>{(b) => <VaultBody token={p.c.token} body={b()} />}</Match>
          <Match when={saveOf(p.c.body)}>{(b) => <SaveBody token={p.c.token} body={b()} />}</Match>
          <Match when={dropdownOf(p.c.body)}>{(b) => <DropdownBody token={p.c.token} body={b()} />}</Match>
        </Switch>
      </div>
    );
  };
  return (
    <div class="password-layer">
      <Show when={card()?.token} keyed>
        {(token) => <Show when={card()?.token === token && card()}>{(c) => <Body c={c()} />}</Show>}
      </Show>
    </div>
  );
}
