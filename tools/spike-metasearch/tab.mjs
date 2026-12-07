// Metasearch spike: one ordinary tab navigation to a search page, to tell an engine
// that blocks this address from one that blocks the shape of the browser's own
// requests. Counts toward the engine's cap in `run.mjs`.
//
//   node tools/spike-metasearch/tab.mjs <search URL>

import { attach, launch, newProfile, sleep, startDisplay } from "../spike-sitedata/lib.mjs";

const url = process.argv[2];
const { display } = await startDisplay();
const b = await launch({ binary: "target/debug/browser", profile: newProfile(), display, url });
await sleep(12000);
const s = await attach(b, new URL(url).origin);
const r = await s.send("Runtime.evaluate", {
  expression: "JSON.stringify({ title: document.title, text: document.body.innerText.slice(0, 300), links: document.querySelectorAll('a').length })",
  returnByValue: true,
});
console.log(r.result.value);
b.child.kill("SIGTERM");
await sleep(2000);
process.exit(0);
