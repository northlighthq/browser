// Saved passwords and keyrings: the cards and the login dropdown drawn on the surface
// over the window (layer.tsx), and the "Passwords & keys" settings (settings.tsx). This
// module holds the open card.
//
// The browser decides everything; this page draws what it is sent (`UiPasswordCard`,
// `UiPasswords` in the state) and reports clicks and typed text. Secrets:
// - A password, PIN or recovery code typed here is sent once (`secret` action); no copy
//   is kept in a signal or a variable. It stays in its field while the browser checks
//   it, so that a wrong one can be corrected, and the field is cleared when the card
//   moves on or closes. While it is in the field, the text is in this renderer's memory,
//   which nothing can zero.
// - A saved password never comes here to be filled: the browser sends it straight to the
//   page's renderer. Only "Reveal" (shown for a while, then dropped) and "Copy" bring
//   one here, after a fresh unlock-method check.

import { createSignal, untrack } from "solid-js";
import type { CardAction } from "../../bindings/CardAction";
import type { UiCard } from "../../bindings/UiCard";
import type { UiPasswordCard } from "../../bindings/UiPasswordCard";
import { send } from "../../app/bridge";
import { endSurface } from "../../layout/surface";
import { MOTION } from "../../app/motion";

declare global {
  // The open card's contents, for the end-to-end tests (never holds a saved password).
  var passwordCard: UiPasswordCard | undefined;
}

/** How long a card's closing animation runs, in ms; the menus' (styles/passwords.css). */
const CLOSE_MS = MOTION.exit;

/** `sheet`: drawn in a sheet in the sidebar, not on the surface. */
export type Card = { token: number; body: UiCard; sheet: boolean };

export const [card, setCard] = createSignal<Card | null>(null);
export const [closing, setClosing] = createSignal(false);

/** Takes in a card the browser sent; `body: null` closes it. */
export function onPasswordCard(message: UiPasswordCard) {
  const now = untrack(card);
  if (message.body === null) {
    globalThis.passwordCard = undefined;
    if (now?.token !== message.token) return;
    setClosing(true);
    setTimeout(() => {
      const c = untrack(card);
      if (c?.token === message.token && untrack(closing)) {
        setCard(null);
        setClosing(false);
        if (!c.sheet) endSurface(message.token, true);
      }
    }, CLOSE_MS);
    return;
  }
  // A recovery code is not left where the tests (or anything else) can read it later.
  globalThis.passwordCard = message.body.card === "vault" && message.body.step.step === "code" ? undefined : message;
  if (now && now.token !== message.token && !now.sheet) endSurface(now.token, false);
  setClosing(false);
  setCard({ token: message.token, body: message.body, sheet: message.sheet });
}

/** Reports what the user did on card `token`. */
export const act = (token: number, action: CardAction) => send({ cmd: "password_card", token, action });
