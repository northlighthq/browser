// Password cards as a sheet rising in the sidebar, or in the settings' column while the
// settings cover the sidebar: unlocking, setting up and saving ask here instead of over
// the page. Only the login dropdown hangs from its field on the surface
// (overlays/passwords/layer.tsx). A card turns into another in place.

import { createEffect, Match, on, Show, Switch } from "solid-js";
import type { UiCard } from "../bindings/UiCard";
import { act, card, closing } from "../overlays/passwords/state";
import { VaultBody } from "../overlays/passwords/vault";
import { SaveBody } from "../overlays/passwords/save";
import { SavedBody } from "../overlays/passwords/saved";

/** The cards a sheet draws; the login dropdown hangs from its field on the page. */
export type SheetCard = Extract<UiCard, { card: "vault" | "save" | "saved" }>;

/** The open password card when the browser asks for it in a sheet. */
export const sheetCard = () => {
  const c = card();
  return c?.sheet && c.body.card !== "dropdown" ? { token: c.token, body: c.body as SheetCard } : null;
};

/** Where the sidebar or the settings' column shows the password sheet. */
export function PasswordSheetSlot() {
  return (
    <Show when={sheetCard()?.token} keyed>
      {(token) => <Show when={sheetCard()?.token === token && sheetCard()}>{(c) => <PasswordSheet token={token} body={c().body} />}</Show>}
    </Show>
  );
}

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
      classList={{ closing: closing(), toast: props.body.card === "saved" && props.body.state !== "failed" }}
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
