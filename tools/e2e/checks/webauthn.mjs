// WebAuthn requests drawn by the browser (ADR 0073): a page's request for a security key
// or passkey is a card under the address bar, never Chrome's dialog over the page. The
// page talks to DevTools' virtual authenticator (`WebAuthn.enable` with `enableUI`, so
// that Chromium goes through its request dialog as it does for a real key).
//
// Order: any time a fixture page can be opened in the active tab. Each check opens a
// host of its own under localhost (a secure context), removes its virtual authenticator
// and leaves the tab on that page with no request waiting.

import { generateKeyPairSync } from "node:crypto";
import { server } from "../lib/fixtures.mjs";
import { check, command, needsPatch, Session, sleep, STOCK_LIBCEF, stderr, targets, ui, uiState, waitFor } from "../lib/harness.mjs";

const site = (host) => `http://${host}.localhost:${server.address().port}`;

/** Opens `url` in the active tab; returns a DevTools session on its page with WebAuthn enabled. */
async function openPage(url) {
  if (stderr.includes(STOCK_LIBCEF.webauthn)) {
    throw needsPatch("the card needs the libcef WebAuthn patches (docs/adr/0073-webauthn-requests-in-the-browsers-interface.md); Chrome's dialog asks instead");
  }
  await command({ cmd: "navigate", input: url });
  const page = await waitFor(`page ${url}`, async () => (await targets()).find((t) => t.url === url));
  const s = new Session(page.webSocketDebuggerUrl);
  await waitFor("page loaded", () => s.eval("document.readyState === 'complete'"));
  await s.send("WebAuthn.enable", { enableUI: true });
  return s;
}

/** Adds a USB security key that keeps passkeys and waits for a touch until told otherwise. */
const addKey = async (s) =>
  (
    await s.send("WebAuthn.addVirtualAuthenticator", {
      options: {
        protocol: "ctap2",
        transport: "usb",
        hasResidentKey: true,
        hasUserVerification: true,
        isUserVerified: true,
        automaticPresenceSimulation: false,
      },
    })
  ).authenticatorId;

/** Starts `expression` (a promise) in the page; its outcome lands in `window.outcome`. */
const start = (s, expression) =>
  s.eval(`(window.outcome = null, ${expression}.then(
    (v) => (window.outcome = { ok: v }),
    (e) => (window.outcome = { error: e.name })), true)`);

const outcome = (s) => waitFor("the request's outcome", async () => JSON.parse((await s.eval("JSON.stringify(window.outcome)")) ?? "null"));

/** The request the card shows, once it shows one matching `ready`. */
const shown = (ready) =>
  waitFor("the WebAuthn card", async () => {
    const w = (await uiState()).webauthn;
    if (!w || !ready(w.step)) return null;
    return (await ui.eval("!!document.querySelector('.notice.webauthn')")) ? w : null;
  });

const cardGone = () =>
  waitFor("the card gone", async () => !(await uiState()).webauthn && !(await ui.eval("!!document.querySelector('.notice.webauthn')")));

/** Clicks the card's button labelled `label`. */
const clickButton = (label) =>
  ui.eval(`(() => {
    const b = [...document.querySelectorAll(".notice.webauthn .notice-actions button")].find((b) => b.textContent.trim() === ${JSON.stringify(label)});
    if (!b) throw new Error("no button " + ${JSON.stringify(label)});
    b.click();
  })()`);

const bytes = (text) => Buffer.from(text).toString("base64");

export const createCancelled = check("a security key request is the browser's card, which names the site and cancels", async () => {
  const host = "webauthn-create";
  const s = await openPage(`${site(host)}/one.html`);
  const key = await addKey(s);
  try {
    await start(
      s,
      `navigator.credentials.create({ publicKey: {
        rp: { id: "${host}.localhost", name: "\\u202eevil" },
        user: { id: new Uint8Array([1, 2, 3]), name: "carol@example.test", displayName: "Carol" },
        challenge: new Uint8Array(32),
        pubKeyCredParams: [{ type: "public-key", alg: -7 }],
        authenticatorSelection: { residentKey: "required", userVerification: "discouraged" },
      } })`,
    );
    const w = await shown(() => true);
    if (w.step.rp !== `${host}.localhost`) throw new Error(`the card names ${w.step.rp}`);
    if (!w.step.create) throw new Error("the card does not say it creates a passkey");
    const head = await ui.eval(`document.querySelector(".notice.webauthn").innerText`);
    if (!head.includes("Create a passkey") || !head.includes(`${host}.localhost`)) throw new Error(`the card reads: ${head}`);
    // An answer to a step that is not the one shown is refused, and the request waits on.
    // Commands are carried out after the query is answered, so the refusal shows only in
    // its effect: the same step stays on the card and the page gets no outcome.
    await command({ cmd: "answer_web_authn", request: w.request, generation: w.generation - 1, answer: { do: "cancel" } });
    await sleep(500);
    if ((await s.eval("JSON.stringify(window.outcome)")) !== "null") throw new Error("the request ended on a stale answer");
    const after = (await uiState()).webauthn;
    if (after?.request !== w.request || after?.generation !== w.generation) {
      throw new Error(`the card changed on a stale answer: ${JSON.stringify(after)}`);
    }
    await clickButton(w.step.cancel ?? "Cancel");
    const result = await outcome(s);
    if (result.error !== "NotAllowedError") throw new Error(`the page got ${JSON.stringify(result)}`);
    await cardGone();
  } finally {
    await s.send("WebAuthn.removeVirtualAuthenticator", { authenticatorId: key });
    s.close();
  }
});

export const accountChosen = check("a passkey sign-in with two accounts lets the card choose one", async () => {
  const host = "webauthn-get";
  const rpId = `${host}.localhost`;
  const s = await openPage(`${site(host)}/one.html`);
  const key = await addKey(s);
  try {
    for (const [n, name] of [
      [1, "first@example.test"],
      [2, "second@example.test"],
    ]) {
      const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
      await s.send("WebAuthn.addCredential", {
        authenticatorId: key,
        credential: {
          credentialId: bytes(`credential-${n}`),
          isResidentCredential: true,
          rpId,
          privateKey: privateKey.export({ format: "der", type: "pkcs8" }).toString("base64"),
          userHandle: bytes(`user-${n}`),
          userName: name,
          userDisplayName: `User ${n}`,
          signCount: 0,
        },
      });
    }
    await s.send("WebAuthn.setAutomaticPresenceSimulation", { authenticatorId: key, enabled: true });
    await start(
      s,
      `navigator.credentials.get({ publicKey: { rpId: "${rpId}", challenge: new Uint8Array(32), userVerification: "discouraged" } })
        .then((c) => new TextDecoder().decode(c.response.userHandle))`,
    );
    const w = await shown((step) => step.layout === "accounts");
    const names = w.step.accounts.map((a) => a.name).sort();
    if (names.join() !== "first@example.test,second@example.test") throw new Error(`the card offers ${names}`);
    const index = w.step.accounts.findIndex((a) => a.name === "second@example.test");
    await ui.eval(`document.querySelectorAll(".notice.webauthn .webauthn-row")[${index}].click()`);
    const result = await outcome(s);
    if (result.ok !== "user-2") throw new Error(`the page got ${JSON.stringify(result)}`);
    await cardGone();
  } finally {
    await s.send("WebAuthn.removeVirtualAuthenticator", { authenticatorId: key });
    s.close();
  }
});
