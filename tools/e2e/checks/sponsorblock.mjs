// SponsorBlock (docs/adr/0055-sponsorblock.md): skipping marked segments of videos on
// watch pages, against the fake API and watch pages of lib/fixtures.mjs. Every launch
// passes --sponsorblock-api and --sponsorblock-video-host, so lookups reach the fake
// server only and its host counts as YouTube's.
//
// Order: anywhere after the first tab loads, in the order listed here: the first check
// opens the watch page with the feature off, the next turn it on and use that tab. The
// third one puts the default choices back (off) and closes the tab; the last one turns
// the feature on and off again in tabs of its own.

import { check, command, shownTarget, sleep, ui, uiState, waitFor } from "../lib/harness.mjs";
import { sha256, sponsorApi, sponsorLog, sponsorVideoHost, sponsorVideos } from "../lib/fixtures.mjs";

const A = "sbVideoAAAA";
const B = "sbVideoBBBB";
const watchUrl = (id) => `http://${sponsorVideoHost}:${new URL(sponsorApi).port}/watch?v=${id}`;
const apiRequests = () => sponsorLog.filter((r) => r.path.startsWith("/api/"));

let page = null;
/** The watch page's tab, as a DevTools session (the shown one). */
const watchPage = async () => {
  page ??= await shownTarget("the watch page", (t) => t.type === "page" && t.url.includes(sponsorVideoHost));
  return page;
};
/** The video's current time. */
const now = async () => (await watchPage()).eval("document.getElementById('v').currentTime");
/** Seeks to `t` and plays at normal speed; muted, so no audio device is needed. */
const playFrom = async (t) =>
  (await watchPage()).eval(`(async () => { const v = document.getElementById('v');
    if (v.readyState < 1) await new Promise((r) => v.addEventListener('loadedmetadata', r, { once: true }));
    v.currentTime = ${Number(t)}; await v.play(); return v.duration; })()`, true);
const pause = async () => (await watchPage()).eval("document.getElementById('v').pause()");

export const sponsorBlockOffSendsNothing = check("SponsorBlock is off by default: a watch page plays through its segment and nothing is looked up", async () => {
  if ((await uiState()).settings.sponsorblock.enabled) throw new Error("SponsorBlock is on by default");
  await command({ cmd: "open_tab", url: watchUrl(A) });
  const duration = await playFrom(1.5);
  if (Math.abs(duration - 30) > 0.5) throw new Error(`the fixture medium lasts ${duration} s`);
  // Through the sponsor segment's start (2 s) and on.
  await waitFor("playback past 3.5 s", async () => (await now()) > 3.5, 8000);
  const t = await now();
  await pause();
  if (t > 11) throw new Error(`the video skipped to ${t} s with SponsorBlock off`);
  if (apiRequests().length) throw new Error(`looked up with SponsorBlock off: ${apiRequests().map((r) => r.path).join(", ")}`);
  if ((await uiState()).skipNotice) throw new Error("a skip notice shows with SponsorBlock off");
});

export const sponsorBlockSkipsAndUndoes = check("SponsorBlock on: one lookup by hash prefix only, the sponsor segment is skipped with a notice, Undo plays it", async () => {
  const defaults = (await uiState()).settings.sponsorblock;
  await command({ cmd: "set_sponsor_block", sponsorblock: { ...defaults, enabled: true } });
  // Turning it on looks up the open watch page.
  const request = await waitFor("the lookup", () => apiRequests()[0], 10000);
  const prefix = sha256(A).slice(0, 5);
  if (request.path !== `/api/skipSegments/${prefix}`) throw new Error(`lookup path ${request.path}, expected the 5-character prefix ${prefix}`);
  const whole = `${request.path}?${request.query}`;
  if (whole.includes(A) || whole.includes(sha256(A).slice(0, 6))) throw new Error(`the lookup carries more than the prefix: ${whole}`);
  const categories = JSON.parse(decodeURIComponent(new URLSearchParams(request.query).get("categories") ?? "null"));
  const all = ["sponsor", "selfpromo", "interaction", "intro", "outro", "preview", "music_offtopic", "filler"];
  if (JSON.stringify(categories) !== JSON.stringify(all)) throw new Error(`categories ${JSON.stringify(categories)}: every lookup should ask for all`);
  for (const header of ["cookie", "referer", "origin"]) {
    if (request.headers[header] !== undefined) throw new Error(`the lookup sent ${header}: ${request.headers[header]}`);
  }
  if (request.host !== new URL(sponsorApi).host) throw new Error(`the lookup went to ${request.host}`);

  // Playback crossing the start (2 s) jumps to the end (12 s); the decoy's segment
  // (0-29 s, another video sharing the prefix) is never used.
  await playFrom(1.2);
  await waitFor("the skip", async () => (await now()) >= 12, 8000);
  const after = await now();
  if (after > 15) throw new Error(`skipped to ${after} s, expected the segment's end (12 s)`);
  const notice = await waitFor("the skip notice", async () => (await uiState()).skipNotice, 5000);
  if (notice.label !== "sponsor" || notice.from !== 2 || notice.to !== 12) throw new Error(`notice ${JSON.stringify(notice)}`);
  // A toast at the foot of the sidebar's notices, never the page's place.
  await waitFor("the notice drawn", () => ui.eval("document.querySelector('.notice-tray .notice-toast.skip-notice')?.textContent ?? ''"), 3000)
    .then((text) => {
      if (!text.includes("Skipped sponsor, 0:02 to 0:12")) throw new Error(`the notice reads ${text}`);
    });

  // Undo: back to the segment's start, and the segment plays this time.
  await ui.eval("document.querySelector('.skip-notice .button').click()");
  await waitFor("the seek back", async () => {
    const t = await now();
    return t >= 2 && t < 4;
  }, 5000);
  await waitFor("playback inside the segment", async () => (await now()) > 4, 6000);
  const inside = await now();
  if (inside >= 11) throw new Error(`the undone segment was skipped again (at ${inside} s)`);
  await waitFor("the notice gone", async () => !(await uiState()).skipNotice, 3000);
  // The muted segment (14-16 s) and the self-promotion (20-25 s, off by default) are
  // not skipped: seek just before them and play through.
  await playFrom(19.6);
  await waitFor("playback past 21 s", async () => (await now()) > 21, 6000);
  if ((await now()) > 24) throw new Error("the self-promotion segment was skipped while its category is off");
  await pause();
  if (apiRequests().length !== 1) throw new Error(`${apiRequests().length} lookups for one video`);
});

export const sponsorBlockFollowsSpaNavigation = check("SponsorBlock follows a watch page that changes videos without loading (history.pushState)", async () => {
  const defaults = (await uiState()).settings.sponsorblock;
  try {
    if (!defaults.enabled) throw new Error("relies on the previous check turning SponsorBlock on");
    const session = await watchPage();
    await session.eval(`history.pushState({}, "", "/watch?v=${B}"); const v = document.getElementById('v');
      v.src = "/media.wav?b"; v.load();`);
    const prefix = sha256(B).slice(0, 5);
    await waitFor("the second lookup", () => apiRequests().find((r) => r.path === `/api/skipSegments/${prefix}`), 10000);
    if (!sponsorVideos[B]) throw new Error("fixture missing");
    // B's segment is 3-15 s.
    await playFrom(2.4);
    await waitFor("the skip in the second video", async () => (await now()) >= 15, 8000);
    const notice = await waitFor("its notice", async () => (await uiState()).skipNotice, 5000);
    if (notice.from !== 3 || notice.to !== 15) throw new Error(`notice ${JSON.stringify(notice)}`);
    await pause();
    // Turned off, the page skips nothing any more.
    await command({ cmd: "set_sponsor_block", sponsorblock: { ...defaults, enabled: false } });
    await waitFor("off", async () => !(await uiState()).settings.sponsorblock.enabled);
    await sleep(300);
    await playFrom(2.4);
    await waitFor("playback past 4 s", async () => (await now()) > 4, 8000);
    if ((await now()) > 14) throw new Error("skipped after SponsorBlock was turned off");
    await pause();
  } finally {
    await command({ cmd: "set_sponsor_block", sponsorblock: { ...defaults, enabled: false } });
    page?.close();
    page = null;
    const tab = (await uiState()).tabs.find((t) => t.url.includes(sponsorVideoHost));
    if (tab) await command({ cmd: "close_tab", id: tab.id });
  }
});

// Answers are kept per session: video A, answered for the default session by the checks
// above (and still fresh there), is looked up again for a private tab, and again for
// the next private session once the first ended with its tab. Turns the feature on and
// off again, and closes its tabs.
export const sponsorBlockSessionsApart = check("SponsorBlock answers of one session never serve another: a private tab looks the video up itself", async () => {
  const defaults = (await uiState()).settings.sponsorblock;
  const before = (await uiState()).active;
  const prefix = `/api/skipSegments/${sha256(A).slice(0, 5)}`;
  const lookupsOfA = () => apiRequests().filter((r) => r.path === prefix).length;
  const opened = [];
  try {
    await command({ cmd: "set_sponsor_block", sponsorblock: { ...defaults, enabled: true } });
    const start = lookupsOfA();
    if (start < 1) throw new Error("relies on the checks above looking A up in the default session");
    // The default session still has its answer: no request.
    await command({ cmd: "open_tab", url: watchUrl(A) });
    opened.push(await waitFor("the default tab", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === watchUrl(A) && !x.loading)?.id; }));
    await sleep(1000);
    if (lookupsOfA() !== start) throw new Error("the default session looked A up again within its answer's lifetime");
    for (const n of [1, 2]) {
      await command({ cmd: "new_private_tab" });
      const priv = await waitFor("a private tab", async () => { const x = await uiState(); const t = x.tabs.find((t) => t.id === x.active); return t?.session.kind === "private" && t; });
      await command({ cmd: "navigate", input: watchUrl(A) });
      await waitFor(`private session ${n}'s own lookup`, () => lookupsOfA() === start + n, 10000);
      await command({ cmd: "close_tab", id: priv.id });
      await waitFor("the private tab closed", async () => !(await uiState()).tabs.some((t) => t.id === priv.id));
    }
  } finally {
    await command({ cmd: "set_sponsor_block", sponsorblock: { ...defaults, enabled: false } });
    for (const id of opened) if ((await uiState()).tabs.some((t) => t.id === id)) await command({ cmd: "close_tab", id });
    await command({ cmd: "activate", id: before, focus: true });
  }
});
