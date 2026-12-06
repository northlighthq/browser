// Link hints in the browser's interface (`input/hints.rs`, `shell/link_hints.rs`): the
// browser asks for this page's targets (in the sidebar and the top bar), gives out the
// labels once the shown page reported its own, and sends what is typed. The labels are
// drawn in a layer over each document; they are placed through custom properties set
// with the CSSOM, which the page's Content-Security-Policy allows, and coloured by the
// theme's tokens (hints.css). A live region tells screen readers what to do.

import { topBarDoc } from "../layout/topbar";
import { send } from "./bridge";
import { requestAddressFocus } from "./focus";

/** What can be clicked or typed into. */
const TARGETS = [
  "button",
  "a[href]",
  "input:not([type=hidden])",
  "select",
  "textarea",
  "summary",
  "[contenteditable='true']",
  "[tabindex]:not([tabindex='-1'])",
  ".row.tab",
  ".row.group-header",
  ".pinned-grid .tile",
  ...["button", "tab", "menuitem", "option", "checkbox", "switch", "radio", "link"].map((r) => `[role='${r}']`),
].join(",");

type Target = { el: HTMLElement; doc: Document };

let targets: Target[] = [];
let labels: { span: HTMLElement; label: string }[] = [];

const documents = () => [document, topBarDoc()].filter((d): d is Document => !!d);

/** The element's first box inside its window, if it has one. */
function box(el: HTMLElement): DOMRect | undefined {
  const view = el.ownerDocument.defaultView;
  if (!view) return undefined;
  return [...el.getClientRects()].find((r) => r.width > 1 && r.height > 1 && r.bottom > 0 && r.right > 0 && r.top < view.innerHeight && r.left < view.innerWidth);
}

/** Whether `el` can be seen and is not covered at its centre. */
function reachable(el: HTMLElement, r: DOMRect): boolean {
  if ((el as HTMLButtonElement).disabled || el.closest("[inert], [aria-hidden='true'], .closing, .hints-layer")) return false;
  const style = el.ownerDocument.defaultView?.getComputedStyle(el);
  if (!style || style.visibility === "hidden" || style.opacity === "0") return false;
  const hit = el.ownerDocument.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
  return !!hit && (hit === el || el.contains(hit));
}

/** Finds the targets on screen and tells the browser how many there are. */
export function collectHints() {
  clearHints();
  const found: Target[] = [];
  for (const doc of documents()) {
    for (const el of doc.querySelectorAll<HTMLElement>(TARGETS)) {
      const r = box(el);
      if (!r || !reachable(el, r)) continue;
      // A control inside another target at the same place (a row's title) is one target.
      const last = found.at(-1)?.el;
      if (last?.contains(el)) continue;
      found.push({ el, doc });
    }
  }
  targets = found;
  send({ cmd: "hint_targets", count: targets.length });
}

function layer(doc: Document): HTMLElement {
  const existing = doc.querySelector<HTMLElement>(":scope > body > .hints-layer");
  if (existing) return existing;
  const div = doc.createElement("div");
  div.className = "hints-layer";
  div.setAttribute("aria-hidden", "true");
  doc.body.append(div);
  return div;
}

/** The live region that says what to do, in this page's main document. */
function announce(text: string) {
  let region = document.querySelector<HTMLElement>(".hints-announce");
  if (!region) {
    region = document.createElement("div");
    region.className = "hints-announce";
    region.setAttribute("role", "status");
    region.setAttribute("aria-live", "polite");
    document.body.append(region);
  }
  region.textContent = text;
}

/** Draws the labels this page was given, one per target in order. */
export function showHints(given: string[], total: number, newTab: boolean) {
  labels = targets.slice(0, given.length).map(({ el, doc }, i) => {
    const label = given[i] ?? "";
    const r = box(el) ?? el.getBoundingClientRect();
    const view = doc.defaultView;
    const span = doc.createElement("span");
    span.className = "hint";
    span.append(doc.createElement("b"), doc.createTextNode(label));
    span.style.setProperty("--x", `${Math.round(Math.max(0, Math.min(r.left - 2, (view?.innerWidth ?? 0) - 24)))}px`);
    span.style.setProperty("--y", `${Math.round(Math.max(0, Math.min(r.top - 2, (view?.innerHeight ?? 0) - 18)))}px`);
    layer(doc).append(span);
    return { span, label };
  });
  for (const doc of documents()) doc.addEventListener("pointerdown", cancel, true);
  const what = newTab ? "Links open in a new tab. " : "";
  announce(`${total} ${total === 1 ? "hint" : "hints"}. ${what}Type a hint's letters to choose it, Escape to cancel.`);
}

/** Dims the typed letters of matching labels and hides the others. */
export function filterHints(typed: string, left: number) {
  for (const { span, label } of labels) {
    const match = label.startsWith(typed);
    span.classList.toggle("out", !match);
    const [done, rest] = [span.firstChild as HTMLElement, span.lastChild as Text];
    done.textContent = match ? typed : "";
    rest.textContent = match ? label.slice(typed.length) : label;
  }
  announce(`${left} ${left === 1 ? "hint matches" : "hints match"} ${typed.toUpperCase()}.`);
}

/** Acts on this page's target `index` and takes the labels away. */
export function activateHint(index: number) {
  const target = targets[index];
  clearHints();
  if (!target?.el.isConnected) return;
  const { el } = target;
  const id = Number(el.dataset.id);
  if (el.matches(".row.tab, .pinned-grid .tile") && Number.isFinite(id)) send({ cmd: "activate", id, focus: true });
  else if (el.closest(".omnibox-wrap")) requestAddressFocus();
  else if (el.matches("input, textarea, select, [contenteditable='true']")) el.focus();
  else {
    el.focus({ preventScroll: true });
    el.click();
  }
}

function cancel() {
  clearHints();
  send({ cmd: "cancel_hints" });
}

/** Takes every label away. */
export function clearHints() {
  for (const doc of documents()) {
    doc.removeEventListener("pointerdown", cancel, true);
    doc.querySelector(":scope > body > .hints-layer")?.remove();
  }
  labels = [];
}

/** The session ended without a choice. */
export function endHints() {
  const shown = labels.length > 0;
  clearHints();
  targets = [];
  if (shown) announce("Hints closed.");
}

/** There was nothing to label. */
export function noHints() {
  clearHints();
  targets = [];
  announce("Nothing to label here.");
}
