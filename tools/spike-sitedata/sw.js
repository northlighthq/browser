// Fixture service worker of the site-data spike. It claims every page of its origin and
// answers any request for the browser's internal paths (/__nl_*) with a document of its
// own, so a test can tell whether a request for such a path reached the worker. It also
// reports, on /__sw_report, the paths it intercepted and the paths of every window of
// its origin it can see (controlled or not).
const seen = [];
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));
self.addEventListener("fetch", (e) => {
  const url = new URL(e.request.url);
  if (url.pathname.startsWith("/__nl_")) {
    seen.push(url.pathname);
    e.respondWith(new Response("<!doctype html><title>sw-owned</title><meta name=nl-nonce content=sw>", { headers: { "content-type": "text/html" } }));
  } else if (url.pathname === "/__sw_report") {
    e.respondWith((async () => {
      const windows = await self.clients.matchAll({ includeUncontrolled: true, type: "window" });
      return new Response(JSON.stringify({ seen, windows: windows.map((c) => new URL(c.url).pathname) }), { headers: { "content-type": "application/json" } });
    })());
  }
});
