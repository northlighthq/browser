// The tab list with the keyboard: the active tab is the list's one stop in the Tab
// order (the others take the focus from the arrow keys only; a collapsed folder is the
// stop while it hides the active tab), Up and Down move between pinned tiles, tabs and
// folder rows as they are shown, Home and End go to either end. Enter shows the
// focused tab and gives its page the focus, Space shows it and keeps the focus here.
// A folder row handles its own keys (rows.tsx: Enter, Space, Left, Right, F2). Escape
// gives the focus back to the page.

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

/** Gives the list's stop the focus (the active tab, or the folder hiding it), else the first row (F6). */
export function focusTabList() {
  const all = rows();
  focusRow(all.find((el) => el.classList.contains("active")) ?? all.find((el) => el.tabIndex === 0) ?? all[0]);
}

document.addEventListener("keydown", (e) => {
  const row = e.target instanceof HTMLElement ? e.target : null;
  // Only keys pressed on a row itself: its buttons (close, mute) keep their own keys.
  if (!row?.matches(ROWS) || e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
  const all = rows();
  const at = all.indexOf(row);
  const id = Number(row.dataset.id);
  const folder = row.classList.contains("group-header");
  let handled = true;
  if (e.key === "ArrowDown") focusRow(all[Math.min(at + 1, all.length - 1)]);
  else if (e.key === "ArrowUp") focusRow(all[Math.max(at - 1, 0)]);
  else if (e.key === "Home") focusRow(all[0]);
  else if (e.key === "End") focusRow(all.at(-1));
  else if (!folder && e.key === "Enter" && !e.shiftKey) send({ cmd: "activate", id, focus: true });
  else if (!folder && e.key === " ") send({ cmd: "activate", id, focus: false });
  else if (e.key === "Escape") focusPage();
  else handled = false;
  if (handled) e.preventDefault();
});
