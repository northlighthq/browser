// Notices: where each kind is drawn (`ui::notices` decides, notices/host.tsx draws). A
// message about what was just done in the page hangs from the address bar, a message of
// the browser's own rises in the tray from the sidebar's bottom over its footer, as the
// sheets do, and a page's question comes before a message about the page, which waits
// behind it. The tray's order with a plugin's notice is checked in plugin-requests.mjs.
// SponsorBlock's notices are drawn in the video's player, not here (sponsorblock.mjs).
//
// Order: any time the seeded protected container 7 ("Bank") is still locked and its
// keyring missing, and the address bar is in the sidebar. The checks dismiss what they
// show and answer what they ask.

import { origin } from "../lib/fixtures.mjs";
import { check, command, noticeMatching, Session, targets, ui, uiState, waitFor } from "../lib/harness.mjs";

const REFUSED = "user name or password";
const LOCKED = "Bank";

/**
 * The rectangle of the first element matching `selector` in the UI page once nothing in
 * its region moves any more (cards enter with an animation), or null.
 */
const rectOf = (selector) =>
  ui.eval(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    const region = el?.closest(".notice-region") ?? el;
    if (!el || region.getAnimations({ subtree: true }).some((a) => a.playState === "running" || a.pending)) return null;
    const r = el.getBoundingClientRect();
    return JSON.stringify({ top: r.top, bottom: r.bottom, left: r.left, right: r.right });
  })()`).then((json) => (json ? JSON.parse(json) : null));

/** Waits until no notice but those leaving (`leaveWithGhost`) is drawn in `region`. */
const regionEmpty = (region) =>
  waitFor(`nothing in the ${region}`, () => ui.eval(`!document.querySelector(".notice-${region} .notice:not(.leaving *):not(.leaving)")`));

export const placements = check("a refused address hangs from the address bar, a browser message rises over the footer, and neither takes the keyboard", async () => {
  if (await noticeMatching(REFUSED)) throw new Error("a refused address is still waiting from an earlier check");
  await command({ cmd: "navigate", input: "user:hunter2@127.0.0.1" });
  const refused = await waitFor("the refused address's message", () => noticeMatching(REFUSED));
  await command({ cmd: "new_container_tab", container: 7 });
  const locked = await waitFor("the locked container's message", () => noticeMatching(LOCKED));
  try {
    const order = (await uiState()).noticeOrder;
    const placed = (id) => order.find((s) => s.kind === "notice" && s.id === id)?.placement;
    if (placed(refused.id) !== "page" || placed(locked.id) !== "tray") throw new Error(`arranged as ${JSON.stringify(order)}`);
    // Each in its place, at once: under the address bar, and over the footer from the
    // sidebar's bottom edge.
    const page = await waitFor("the page's card", () => rectOf(".notice-page .notice.browser-notice"));
    const tray = await waitFor("the tray's card", () => rectOf(".notice-tray .notice.browser-notice"));
    const address = await rectOf(".omnibox-wrap");
    const footer = await rectOf(".footer");
    if (Math.abs(page.top - address.bottom) > 16) throw new Error(`the page's card starts at ${page.top}, the address bar ends at ${address.bottom}`);
    const bottom = await ui.eval("innerHeight");
    if (Math.abs(tray.bottom - bottom) > 1 || tray.top >= footer.top) {
      throw new Error(`the tray's card spans ${tray.top}-${tray.bottom}, the footer starts at ${footer.top} and the sidebar ends at ${bottom}`);
    }
    const texts = JSON.parse(await ui.eval(`JSON.stringify([".notice-page", ".notice-tray"].map((r) => document.querySelector(r + " .notice:not(.leaving *)")?.innerText ?? ""))`));
    if (!texts[0].includes("Address not opened") || !texts[0].includes(REFUSED)) throw new Error(`the page's card reads ${texts[0]}`);
    if (!texts[1].includes("Containers") || !texts[1].includes(LOCKED)) throw new Error(`the tray's card reads ${texts[1]}`);
    // Messages never take the keyboard; only a question does.
    if (await ui.eval(`!!document.activeElement?.closest(".notice-page, .notice-tray")`)) throw new Error("a message took the keyboard");
    // Each is dismissed on its own: the other stays.
    await ui.eval(`document.querySelector(".notice-page .notice.browser-notice .notice-close").click(); true`);
    await regionEmpty("page");
    if (!(await noticeMatching(LOCKED))) throw new Error("dismissing the page's message took the tray's too");
  } finally {
    for (const n of [refused, locked]) await command({ cmd: "dismiss_notice", id: n.id });
  }
  await regionEmpty("tray");
});

export const questionBeforeMessage = check("a page's question comes before a message about what was done there, which comes forward once it is answered", async () => {
  const url = `${origin}/one.html?notices`;
  await command({ cmd: "navigate", input: url });
  await waitFor("the page", async () => (await uiState()).url === url);
  const target = await waitFor("the tab's target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  try {
    // A dialog: permission requests may be remembered for the fixture's site by now.
    await page.eval("setTimeout(() => confirm('Notices?')); true");
    const prompt = await waitFor("the question", async () => (await uiState()).prompt);
    await command({ cmd: "navigate", input: "user:hunter2@127.0.0.1" });
    const refused = await waitFor("the refused address's message", () => noticeMatching(REFUSED));
    const pageSlots = (await uiState()).noticeOrder.filter((s) => s.placement === "page").map((s) => s.kind);
    if (pageSlots.join() !== "prompt,notice") throw new Error(`the page's place holds ${pageSlots.join()}`);
    // Only the question is drawn, and it has the keyboard.
    await waitFor("the question drawn", () => ui.eval(`!!document.querySelector(".notice-page .notice.prompt")`));
    if (await ui.eval(`!!document.querySelector(".notice-page .notice.browser-notice")`)) throw new Error("the message is drawn over the question");
    await waitFor("the question has the keyboard", () => ui.eval(`!!document.activeElement?.closest(".notice-page .notice.prompt")`));
    await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
    await waitFor("the message forward", () => ui.eval(`!!document.querySelector(".notice-page .notice.browser-notice:not(.leaving *)")`));
    await command({ cmd: "dismiss_notice", id: refused.id });
    await regionEmpty("page");
  } finally {
    page.close();
  }
});
