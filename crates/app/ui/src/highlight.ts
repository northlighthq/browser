// The sliding highlight behind the active row of a list (the tab list, the settings
// categories, a menu): one shape that springs from row to row instead of each row
// painting its own background.

/**
 * Places `highlight` over `row`, `dy` pixels lower, or hides it when there is no row.
 * It is positioned through CSSOM properties (`--y`, `--h`), which the page's
 * Content-Security-Policy allows (inline style attributes are not).
 */
export function moveHighlight(highlight: HTMLElement, row: HTMLElement | null | undefined, dy = 0): void {
  highlight.classList.toggle("visible", !!row);
  if (!row) return;
  highlight.style.setProperty("--y", `${row.offsetTop + dy}px`);
  highlight.style.setProperty("--h", `${row.offsetHeight}px`);
}
