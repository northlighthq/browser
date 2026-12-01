// Downloads: a sanitized file name, the downloads sheet and its menu.
//
// Order: none; the file must be the only one the run downloaded.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { downloads, downloadsBefore, waitFor, check, ui, surf, uiState, command } from "../lib/harness.mjs";
import { centerOf, rightClick, press } from "../lib/input.mjs";
import { findItem, labelsOf, openMenu, menuClosed, drawnMenu } from "../lib/surface.mjs";

export const sanitizedName = check("downloads are saved with a sanitized name", async () => {
  await command({ cmd: "navigate", input: `${origin}/report.txt` });
  const file = await waitFor("downloaded file", async () => {
    const done = readdirSync(downloads).filter((f) => !f.endsWith(".crdownload") && !downloadsBefore.has(f));
    return done.length ? join(downloads, done[0]) : null;
  });
  if (!file.endsWith("_report.txt") && !file.endsWith("report.txt")) throw new Error(`unexpected name ${file}`);
  if (existsSync(join(downloads, "..", "report.txt"))) throw new Error("file escaped the download directory");
  if (readFileSync(file, "utf8") !== "downloaded content") throw new Error("wrong content");
  const name = basename(file);
  await waitFor("download listed in the UI", async () =>
    (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
  // Each download has a menu in the downloads sheet.
  await ui.eval(`document.querySelector('.footer button[aria-label="Downloads"]').click(); true`);
  await waitFor("sheet", () => ui.eval("!!document.querySelector('[data-download]')"));
  // The sheet slides in: aim at the row once it has arrived.
  await waitFor("sheet in place", () => ui.eval("!document.querySelector('.sheet.downloads').getAnimations({ subtree: true }).length"));
  await rightClick(ui, await centerOf(ui, "[data-download]"));
  const menu = await openMenu("download");
  for (const label of ["Copy file name", "Show in folder"]) {
    if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
  }
  if (findItem(menu.items, "Cancel download")) throw new Error("a finished download offers to cancel");
  // The menu has the keyboard; Escape closes it and gives the focus back to the sheet.
  await waitFor("download menu drawn", () => drawnMenu());
  await press(surf, "Escape");
  await menuClosed();
  await press(ui, "Escape");
  await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.sheet.downloads')")));
});
