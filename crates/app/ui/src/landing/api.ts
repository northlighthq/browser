// The new tab page's requests to the browser (ADR 0069). The page is a `data:`
// document: it has no storage of its own, and everything it shows or changes goes
// through https://new-tab.invalid/, which only the browser answers, and only to its
// own pages. Calls carry the run's token from the page's document. Bodies are sent as
// text so that no preflight is needed; the browser reads them as JSON, strictly.

import type { LandingAction } from "../bindings/LandingAction";
import type { LandingChange } from "../bindings/LandingChange";
import type { LandingNotesChange } from "../bindings/LandingNotesChange";
import type { LandingState } from "../bindings/LandingState";

const ORIGIN = "https://new-tab.invalid";
const token = document.querySelector<HTMLMetaElement>('meta[name="landing-token"]')?.content ?? "";

const call = (path: string) => `${ORIGIN}/landing/${path}?t=${token}`;

/** The browser's answer, or an error carrying its words. */
async function answer<T>(response: Response): Promise<T> {
  if (!response.ok) throw new Error((await response.text()) || `the browser answered ${response.status}`);
  return (await response.json()) as T;
}

async function post<T>(path: string, body: unknown): Promise<T> {
  return answer<T>(
    await fetch(call(path), { method: "POST", body: JSON.stringify(body), cache: "no-store", headers: { "Content-Type": "text/plain" } }),
  );
}

export const loadState = async () => answer<LandingState>(await fetch(call("state"), { cache: "no-store" }));
export const change = (change: LandingChange) => post<LandingState>("change", change);
export const saveNotes = (notes: LandingNotesChange) => post<LandingState>("notes", notes);
export const act = (action: LandingAction) => post<LandingState>("act", action);
export const search = (text: string) => post<Record<string, never>>("search", { text });
export const chooseImage = () => post<LandingState>("choose-image", {});

export const imageUrl = (file: string) => call(`bg/${file}`);
export const PHOTO_URL = `${ORIGIN}/cabin.jpg`;
export const STYLE_URLS = [`${ORIGIN}/landing.css`, `${ORIGIN}/look.css`];

/** Suggestions for `input` from the browser's existing endpoint, which decides what may be sent. */
export async function suggest(input: string, signal: AbortSignal): Promise<string[]> {
  const response = await fetch(`${ORIGIN}/suggest?q=${encodeURIComponent(input)}`, { signal });
  const list: unknown = await response.json();
  return Array.isArray(list) ? list.filter((x): x is string => typeof x === "string").slice(0, 7) : [];
}
