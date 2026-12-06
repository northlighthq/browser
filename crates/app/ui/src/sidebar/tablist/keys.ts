// The tab list with the keyboard: the active tab is the list's one stop in the Tab
// order (the others take the focus from the arrow keys only), the arrows move between
// pinned tiles, tabs and group headers as they are shown, Home and End go to either
// end. Enter shows the focused tab and gives its page the focus, Space shows it and
// keeps the focus here; on a group header both fold or unfold the group, as Left and
// Right do. Escape gives the focus back to the page.

import { send } from "../../app/bridge";
import { focusPage } from "../../app/focus";

/** The rows the arrows visit, in the order they are shown. */
const ROWS = ".pinned-grid .tile, .tabs > .row.tab, .tabs > .row.group-header";

const rows = () =>
  [...document.querySelectorAll<HTMLElement>(ROWS)].filter((el) => !el.classList.contains("closing") && el.getClientRects().length > 0);

function focusRow(el: HTMLElement | undefined) {
  if (!el) return;
  el.focus({ preventScroll: true });
  el.scrollIntoView({ block: "nearest" });
}

/** Gives the active tab the focus, or the first row when no tab is active (F6). */
export function focusTabList() {
  const all = rows();
  focusRow(all.find((el) => el.classList.contains("active")) ?? all[0]);
}

document.addEventListener("keydown", (e) => {
  const row = e.target instanceof HTMLElement ? e.target : null;
  // Only keys pressed on a row itself: its buttons (close, mute) keep their own keys.
  if (!row?.matches(ROWS) || e.ctrlKey || e.altKey || e.metaKey) return;
  const all = rows();
  const at = all.indexOf(row);
  const id = Number(row.dataset.id);
  const group = row.classList.contains("group-header");
  const toggle = (collapsed: boolean) => send({ cmd: "set_group_collapsed", id: Number(row.dataset.group), collapsed });
  let handled = true;
  if (e.key === "ArrowDown") focusRow(all[Math.min(at + 1, all.length - 1)]);
  else if (e.key === "ArrowUp") focusRow(all[Math.max(at - 1, 0)]);
  else if (e.key === "Home") focusRow(all[0]);
  else if (e.key === "End") focusRow(all.at(-1));
  else if (group && (e.key === "Enter" || e.key === " ")) row.click();
  else if (group && e.key === "ArrowLeft") toggle(true);
  else if (group && e.key === "ArrowRight") toggle(false);
  else if (!group && e.key === "Enter" && !e.shiftKey) send({ cmd: "activate", id, focus: true });
  else if (!group && e.key === " ") send({ cmd: "activate", id, focus: false });
  else if (e.key === "Escape") focusPage();
  else handled = false;
  if (handled) e.preventDefault();
});
