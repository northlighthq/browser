// Password cards as a sheet rising in the sidebar: unlocking, setting up and saving
// ask here instead of over the page, unless the settings, which cover the sidebar, are
// what asked (the browser then puts the card on the surface). The cards' bodies are
// the surface's (overlays/passwords); a card turns into another in place.

import { createEffect, Match, on, Switch } from "solid-js";
import type { UiCard } from "../bindings/UiCard";
import { act, closing } from "../overlays/passwords/state";
import { VaultBody } from "../overlays/passwords/vault";
import { SaveBody } from "../overlays/passwords/save";
import { SavedBody } from "../overlays/passwords/saved";

/** The cards a sheet draws; the login dropdown hangs from its field on the page. */
export type SheetCard = Extract<UiCard, { card: "vault" | "save" | "saved" }>;

export function PasswordSheet(props: { token: number; body: SheetCard }) {
  let el!: HTMLElement;
  // Takes the keyboard as the card does: a text field or the main button, never a
  // method row, which would look chosen. A confirmation leaves the keyboard alone.
  const focus = () => {
    if (props.body.card === "saved") return;
    if (el.contains(document.activeElement) && document.activeElement !== el) return;
    el.querySelector<HTMLElement>("input:not([disabled]), .button.primary:not([disabled])")?.focus({ preventScroll: true });
  };
  createEffect(on(() => props.body, () => queueMicrotask(focus)));
  const label = () => (props.body.card === "save" ? "Save password" : props.body.card === "saved" ? "Password saved" : "Saved passwords");
  return (
    <section
      ref={el}
      class="sheet password-sheet"
      classList={{ closing: closing(), toast: props.body.card === "saved" }}
      role={props.body.card === "saved" ? "status" : "dialog"}
      tabindex="-1"
      aria-label={label()}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || closing()) return;
        e.preventDefault();
        e.stopPropagation();
        act(props.token, { do: props.body.card === "save" ? "not_now" : "cancel" });
      }}
    >
      <span class="grabber" aria-hidden="true" />
      <Switch>
        <Match when={props.body.card === "vault" && props.body}>{(b) => <VaultBody token={props.token} body={b()} />}</Match>
        <Match when={props.body.card === "save" && props.body}>{(b) => <SaveBody token={props.token} body={b()} />}</Match>
        <Match when={props.body.card === "saved" && props.body}>{(b) => <SavedBody token={props.token} body={b()} />}</Match>
      </Switch>
    </section>
  );
}
