// Downloads: a sanitized file name, the downloads sheet and its menu.
//
// Order: "downloads are saved with a sanitized name" must download the run's first
// file; "downloads that are programs in disguise" downloads more later.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { activeTitle } from "../lib/harness.mjs";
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

export const disguisedPrograms = check("downloads that are programs in disguise are saved, never deleted, and the downloads sheet opens to say why", async () => {
  const port = new URL(origin).port;
  const before = (await uiState()).active;
  const sheetOpen = () => ui.eval("!!document.querySelector('.sheet.downloads')");
  const download = async (page, name) => {
    const ids = new Set((await uiState()).downloads.map((d) => d.id));
    await command({ cmd: "navigate", input: `${page}/attachment?name=${encodeURIComponent(name)}` });
    return waitFor(`${name} downloaded`, async () => (await uiState()).downloads.find((d) => !ids.has(d.id) && d.state === "done"));
  };
  const closeSheet = async () => {
    if (await sheetOpen()) {
      await press(ui, "Escape");
      await waitFor("sheet closed", async () => !(await sheetOpen()));
    }
  };
  try {
    await command({ cmd: "new_tab" });
    await waitFor("a new tab", async () => (await uiState()).active !== before);
    // A PDF that is a program, from a site with two pages in the session history
    // (127.0.0.1).
    for (const [url, title] of [[`${origin}/two.html`, "Fixture Two"], [`${origin}/one.html`, "Fixture One"]]) {
      await command({ cmd: "navigate", input: url });
      await waitFor(title, async () => (await uiState()).url === url && (await activeTitle()) === title);
    }
    const disguised = await download(origin, "invoice.pdf.exe");
    if (disguised.warning !== "invoice.pdf.exe is a program named like a PDF document.") throw new Error(`warning: ${JSON.stringify(disguised)}`);
    await waitFor("the sheet opened", sheetOpen);
    const shown = await waitFor("the warning in the sheet", () => ui.eval(`document.querySelector('[data-download="${disguised.id}"] .download-warning')?.innerText ?? null`));
    if (shown !== disguised.warning) throw new Error(`the sheet says ${JSON.stringify(shown)}`);
    if (!readdirSync(downloads).includes(disguised.name)) throw new Error(`${disguised.name} is not in the download folder`);
    await closeSheet();

    // A script from that well-known site is not marked; the same from a site new to the
    // session is.
    const known = await download(origin, "setup.sh");
    if (known.warning !== null) throw new Error(`a script from a known site: ${known.warning}`);
    if (await sheetOpen()) throw new Error("the sheet opened for a download without a warning");
    // The site is the page's, where the user clicked: one page of fresh.localhost.
    const freshSite = `http://fresh.localhost:${port}`;
    await command({ cmd: "navigate", input: `${freshSite}/one.html` });
    await waitFor("fresh page", async () => (await uiState()).url === `${freshSite}/one.html` && (await activeTitle()) === "Fixture One");
    const fresh = await download(freshSite, "setup.sh");
    if (fresh.warning !== "setup.sh is a program from fresh.localhost, a site you had not visited in this session and have no bookmark or saved password for.") {
      throw new Error(`warning: ${JSON.stringify(fresh)}`);
    }
    await waitFor("the sheet opened again", sheetOpen);
    // Every file is still there: the browser warns and never deletes.
    for (const d of [disguised, known, fresh]) {
      if (!readdirSync(downloads).includes(d.name)) throw new Error(`${d.name} is not in the download folder`);
    }
    await closeSheet();
  } finally {
    await closeSheet();
    if ((await uiState()).active !== before) await command({ cmd: "close_tab", id: null });
    await command({ cmd: "activate", id: before, focus: true });
  }
});
