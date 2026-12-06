// F6 and Shift+F6 (`regions.rs`): the browser asks this page where its focus is and
// which of its regions are open, decides which region comes next, and asks back for
// that region when it is one of this page's.

import type { Region } from "../bindings/Region";
import { topBarDoc } from "../layout/topbar";
import { focusTabList } from "../sidebar/tablist/keys";
import { send } from "./bridge";
import { findOpen, requestAddressFocus, requestFind } from "./focus";

/** Each region of this page and the element that holds it, best match first. */
const REGIONS: [Region, string][] = [
  ["address_bar", ".omnibox-wrap"],
  ["find_bar", ".find"],
  ["sheet", "section.sheet"],
  ["tab_list", ".pinned-grid, .list"],
];

const OPEN_SHEET = "section.sheet:not(.closing)";

const documents = () => [document, topBarDoc()].filter((d): d is Document => !!d);

const shown = (el: Element | null) => !!el && el.getClientRects().length > 0;

/** The region the element with the focus is in, if any. */
function regionOf(el: Element | null): Region | null {
  for (const [region, selector] of REGIONS) if (el?.closest(selector)) return region;
  return null;
}

/** Answers the browser's question: `interface` says whether this page's views have the focus. */
export function reportRegions(forward: boolean, iface: boolean) {
  const open: Region[] = [];
  if (documents().some((d) => shown(d.querySelector(".omnibox-wrap input")))) open.push("address_bar");
  if (shown(document.querySelector(".pinned-grid .tile, .tabs > .row"))) open.push("tab_list");
  if (shown(document.querySelector(OPEN_SHEET))) open.push("sheet");
  if (findOpen()) open.push("find_bar");
  const focused = iface ? documents().find((d) => d.hasFocus()) : undefined;
  send({ cmd: "cycle_regions", forward, current: regionOf(focused?.activeElement ?? null), open });
}

/** Gives one of this page's regions the focus, as the browser decided. */
export function focusRegion(region: Region) {
  if (region === "address_bar") requestAddressFocus();
  else if (region === "find_bar") requestFind();
  else if (region === "tab_list") focusTabList();
  else if (region === "sheet") {
    const sheet = document.querySelector<HTMLElement>(OPEN_SHEET);
    // The sheet's first control below its header, else its close button.
    const target =
      sheet?.querySelector<HTMLElement>(":scope > :not(header) :is(input, button, a[href], [tabindex='0'])") ??
      sheet?.querySelector<HTMLElement>("header button");
    target?.focus();
  }
}
