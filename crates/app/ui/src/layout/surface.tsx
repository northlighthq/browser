// The surface: a window this page opens once with `window.open`, which the browser
// keeps in an overlay over its window and moves onto it while a menu or the top bar's
// address suggestions are shown. Like the top bar, it shares this page's renderer
// process and this page draws into its document, with one script and one state.
//
// A browser view is opaque, so the surface covers only what it shows and its shadow,
// and paints under them the snapshots of the views it covers, which the browser sends
// with each use (`UiSurface`). Those are pixels of pages: they stay in memory here,
// only while the surface is in use, and are dropped (`ImageBitmap.close`) when it is
// put away. They are decoded with `createImageBitmap` and drawn on a canvas, so the
// page's Content-Security-Policy needs no `img-src` for them.

import { createSignal, type JSX } from "solid-js";
import { render } from "solid-js/web";
import type { UiPanel } from "../bindings/UiPanel";
import type { UiSurface } from "../bindings/UiSurface";
import { send } from "../app/bridge";
import { openChildDocument } from "../app/childdoc";

declare global {
  // Called by the browser process (`ensure_surface` in shell/overlay/) as a user
  // gesture: Chromium lets a page open a window only during one. Web content never
  // reaches this page.
  var openSurface: () => boolean;
}

/** The window name the browser accepts for it; `SURFACE_NAME` in shell/overlay/. */
const SURFACE_NAME = "browser-surface";
/** Most frames to wait for the surface to take its size on the window. */
const SIZE_FRAMES = 30;
/** JPEG quality of the veil; `SNAPSHOT_QUALITY` (85) in the browser's `shell/overlay/snapshots.rs`. */
const VEIL_QUALITY = 0.85;
/** Corner radius of the pages, in DIP; `PAGE_RADIUS` in shell/corner_masks.rs. */
const PAGE_RADIUS = 10;

/** The surface's document, once it is open. */
export const [surfaceDoc, setSurfaceDoc] = createSignal<Document | null>(null);
/** The use drawn now: its place in the window and the panels on it. */
export const [current, setCurrent] = createSignal<UiSurface | null>(null);
/** The use on screen: its animations start when it becomes visible. */
export const [visible, setVisible] = createSignal(false);
/**
 * The use is uncovered on the window: its opening animations run from here, held at
 * their first frame until then, so none of them plays under the veil.
 */
export const [playing, setPlaying] = createSignal(false);

interface Snapshot {
  x: number;
  y: number;
  width: number;
  height: number;
  rounded: boolean;
  bitmap: ImageBitmap | null;
}

/** Uses that have ended: snapshots decoded for them late are dropped at once. */
const ended = new Set<number>();

/** The snapshots of the use drawn now, kept to draw it again when its size changes. */
let snapshots: Snapshot[] = [];
let snapshotsToken = -1;
/**
 * Surface messages received so far, and the number of the one whose snapshots are
 * drawn. A use gets several (its contents at once, its snapshots when they arrive, new
 * sizes), and decoding snapshots takes a while: a message overtaken by a newer one
 * meanwhile is not drawn, only its snapshots are, under the newer one.
 */
let received = 0;
let snapshotsFrom = 0;
let canvas: HTMLCanvasElement | undefined;
/** The canvas the veil is drawn on (`veilImage`). */
let veilCanvas: HTMLCanvasElement | undefined;

function dropSnapshots() {
  for (const s of snapshots) s.bitmap?.close();
  snapshots = [];
  snapshotsToken = -1;
}

/** Decodes base64 with the engine's own decoder (`Uint8Array.fromBase64`). */
const fromBase64 = (text: string): Uint8Array<ArrayBuffer> =>
  (Uint8Array as unknown as { fromBase64: (s: string) => Uint8Array<ArrayBuffer> }).fromBase64(text);

async function decode(message: UiSurface): Promise<Snapshot[]> {
  return Promise.all(
    message.pieces.map(async (p) => {
      let bitmap: ImageBitmap | null = null;
      if (p.image !== null) {
        try {
          const bytes = fromBase64(p.image);
          bitmap = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
        } catch (e) {
          console.error(`cannot decode a snapshot under the surface: ${e}`);
        }
      }
      return { x: p.x, y: p.y, width: p.width, height: p.height, rounded: p.rounded, bitmap };
    }),
  );
}

/** Paints the window background and the snapshots under the surface at `message`'s place. */
function paint(doc: Document, message: UiSurface) {
  if (!canvas) return;
  const dpr = doc.defaultView?.devicePixelRatio ?? 1;
  canvas.width = Math.round(message.width * dpr);
  canvas.height = Math.round(message.height * dpr);
  // CSSOM properties are allowed by the page's Content-Security-Policy.
  canvas.style.setProperty("width", `${message.width}px`);
  canvas.style.setProperty("height", `${message.height}px`);
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.fillStyle = getComputedStyle(doc.body).getPropertyValue("--ground").trim() || "#000";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  for (const s of snapshots) {
    if (!s.bitmap) continue;
    // The part of the view under the surface, in the snapshot's pixels and the canvas's.
    const left = Math.max(s.x, message.x);
    const top = Math.max(s.y, message.y);
    const right = Math.min(s.x + s.width, message.x + message.width);
    const bottom = Math.min(s.y + s.height, message.y + message.height);
    if (right <= left || bottom <= top) continue;
    const scale = s.bitmap.width / s.width;
    ctx.save();
    if (s.rounded) {
      ctx.beginPath();
      ctx.roundRect((s.x - message.x) * dpr, (s.y - message.y) * dpr, s.width * dpr, s.height * dpr, PAGE_RADIUS * dpr);
      ctx.clip();
    }
    ctx.drawImage(
      s.bitmap,
      (left - s.x) * scale,
      (top - s.y) * scale,
      (right - left) * scale,
      (bottom - top) * scale,
      (left - message.x) * dpr,
      (top - message.y) * dpr,
      (right - left) * dpr,
      (bottom - top) * dpr,
    );
    ctx.restore();
  }
}

/** Resolves on the surface's next frame, or on the next task if it is not drawn. */
const frame = (win: Window) =>
  new Promise<void>((resolve) => {
    if (win.document.visibilityState === "visible") win.requestAnimationFrame(() => resolve());
    else setTimeout(resolve, 0);
  });

/**
 * Draws a use of the surface the browser sent and asks the browser to show it, with
 * the veil over it until it has drawn at its size on the window.
 */
export async function onSurface(message: UiSurface) {
  const doc = surfaceDoc();
  const win = doc?.defaultView;
  if (!doc || !win) return;
  const number = ++received;
  if (message.pieces.length > 0) {
    const decoded = await decode(message);
    if (ended.has(message.token) || number < snapshotsFrom) {
      for (const s of decoded) s.bitmap?.close();
      return;
    }
    dropSnapshots();
    snapshots = decoded;
    snapshotsToken = message.token;
    snapshotsFrom = number;
    if (number !== received) {
      const now = current();
      if (now?.token === message.token) paint(doc, now);
      return;
    }
  } else if (message.token !== snapshotsToken) {
    // A use with nothing under it to show.
    dropSnapshots();
    snapshotsToken = message.token;
  }
  paint(doc, message);
  setCurrent(message);
  // Where it is in the window, for the end-to-end test (no pixels).
  doc.body.dataset.place = JSON.stringify([message.x, message.y, message.width, message.height, message.windowWidth, message.windowHeight]);
  doc.body.inert = false;
  if (visible()) {
    // On the window already (the suggestions changed size): it follows in place.
    send({ cmd: "show_surface", token: message.token, veil: null });
    return;
  }
  // The surface waits for this at one pixel in the window's corner: CEF clips it to the
  // window, so it gets its size only when the browser moves it to its place, and draws
  // at that size a few frames later. Until then the browser covers it with the veil, an
  // image of the backdrop drawn here, so nothing else shows.
  // JPEG, as the snapshots: encoding the backdrop of a photo as PNG took tens of ms more.
  const veil = veilImage(doc, message);
  send({ cmd: "show_surface", token: message.token, veil });
  const sized = () => win.innerWidth === message.width && win.innerHeight === message.height;
  for (let i = 0; i < SIZE_FRAMES && !sized(); i++) await frame(win);
  if (current()?.token !== message.token) return;
  setVisible(true);
  // One frame: the surface has drawn at its size the frame it was shown in, which holds
  // the panel at the first frame of its opening animation (`playing`), the look the
  // veil already has, so the veil can go.
  await frame(win);
  if (current()?.token !== message.token) return;
  send({ cmd: "surface_drawn", token: message.token });
  setPlaying(true);
}

/** The panels' own boxes are drawn into the veil, in their colour and corners. */
const PANEL_BOXES =
  ".menu-layer > .menu:not(.sub), .dropdown-layer .suggestions, .password-layer .password-card, .card-layer .site-card, .upload-layer .upload-menu";

/**
 * The veil for `message`: the backdrop with the box of every panel shown at once drawn
 * over it, as a JPEG `data:` URL. The snapshots under the surface come after it is
 * shown, so the backdrop alone is mostly the window colour; with the boxes, the veil
 * looks like the panels' first frame (their contents fade in, see `playing`) rather
 * than a plain rectangle.
 */
function veilImage(doc: Document, message: UiSurface): string | null {
  if (!canvas) return null;
  // One canvas kept for every veil, in memory rather than on the GPU, as it is only ever
  // read back: a new one for each use cost 5-10 ms more on Wayland (GPU raster) for the
  // first use after a launch.
  veilCanvas ??= doc.createElement("canvas");
  const veil = veilCanvas;
  veil.width = canvas.width;
  veil.height = canvas.height;
  const ctx = veil.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  ctx.drawImage(canvas, 0, 0);
  const dpr = doc.defaultView?.devicePixelRatio ?? 1;
  const box = doc.querySelector<HTMLElement>(PANEL_BOXES);
  const at = message.panels.find((p) => p.path.length === 0);
  if (box && at) {
    const style = (doc.defaultView ?? window).getComputedStyle(box);
    const radius = Number.parseFloat(style.borderTopLeftRadius) || 0;
    // Menus draw their edge in a colour of their own; cards and suggestions in the hairline.
    const hairline = (style.getPropertyValue("--menu-edge") || style.getPropertyValue("--hairline")).trim();
    ctx.beginPath();
    ctx.roundRect(at.x * dpr, at.y * dpr, at.width * dpr, at.height * dpr, radius * dpr);
    ctx.fillStyle = style.backgroundColor;
    ctx.fill();
    if (hairline) {
      // The 1 DIP inset hairline of the panels' box-shadow.
      ctx.beginPath();
      ctx.roundRect((at.x + 0.5) * dpr, (at.y + 0.5) * dpr, (at.width - 1) * dpr, (at.height - 1) * dpr, Math.max(radius - 0.5, 0) * dpr);
      ctx.strokeStyle = hairline;
      ctx.lineWidth = dpr;
      ctx.stroke();
    }
  }
  return veil.toDataURL("image/jpeg", VEIL_QUALITY);
}

/** Ends use `token` here: the surface is cleared and the snapshots are dropped. */
export function endSurface(token: number, tell: boolean) {
  ended.add(token);
  // The browser first, so the surface leaves the window as soon as it can.
  if (tell) send({ cmd: "release_surface", token });
  if (current()?.token === token || snapshotsToken === token) {
    setVisible(false);
    setPlaying(false);
    setCurrent(null);
    dropSnapshots();
    // The snapshots stay drawn until the browser has moved the surface away: cleared at
    // once, the surface showed a box of the window's colour where the menu had been for
    // a frame or two. A use that began meanwhile draws its own.
    setTimeout(() => {
      if (current() !== null) return;
      const ctx = canvas?.getContext("2d");
      if (canvas && ctx) ctx.clearRect(0, 0, canvas.width, canvas.height);
    }, CLEAR_AFTER_MS);
    const doc = surfaceDoc();
    if (doc) {
      doc.body.inert = true;
      delete doc.body.dataset.place;
    }
  }
}

/** How long the surface's last snapshots stay drawn after it is released, in ms. */
const CLEAR_AFTER_MS = 200;

/** Lets the browser open the surface, with `content` drawn into it. */
export function mountSurface(content: (doc: Document) => JSX.Element) {
  let opened = false;
  globalThis.openSurface = () => {
    if (opened) return true;
    const doc = openChildDocument(SURFACE_NAME, "Browser surface", "surface");
    if (!doc) return false;
    opened = true;
    // Out of reach of assistive technology and the keyboard while put away.
    doc.body.inert = true;
    doc.addEventListener("contextmenu", (e) => e.preventDefault());
    render(
      () => (
        <>
          <canvas ref={canvas} class="surface-backdrop" aria-hidden="true" />
          {content(doc)}
        </>
      ),
      doc.body,
    );
    setSurfaceDoc(doc);
    return true;
  };
}

/**
 * Moves `el` to where the browser placed the first panel of `use` on the surface, and
 * returns that panel, or null if there is none. CSSOM properties are allowed by the
 * page's Content-Security-Policy.
 */
export function placePanel(el: HTMLElement, use: UiSurface): UiPanel | null {
  const at = use.panels[0];
  if (!at) return null;
  el.style.setProperty("--menu-x", `${at.x}px`);
  el.style.setProperty("--menu-y", `${at.y}px`);
  return at;
}

/**
 * The size `el` is laid out at, in DIP rounded up to whole pixels. The surface is exactly
 * as large as the panels it shows, with no margin around them, so a size rounded down (as
 * `offsetWidth` and `offsetHeight` round) would cut a fraction of a pixel off an edge. The
 * computed size ignores transforms, so an opening animation does not change it.
 */
export function layoutSize(el: HTMLElement): [number, number] {
  const style = getComputedStyle(el);
  const width = parseFloat(style.width);
  const height = parseFloat(style.height);
  return [
    Number.isFinite(width) ? Math.ceil(width) : el.offsetWidth,
    Number.isFinite(height) ? Math.ceil(height) : el.offsetHeight,
  ];
}

/**
 * Returns a function that reports `el`'s size for the use `token` with `report`, only
 * when it changed: the browser places a card again whenever it gets a size.
 */
export function sizeReporter(report: (token: number, size: [number, number]) => void) {
  let reported = "";
  return (el: HTMLElement, token: number) => {
    const size = layoutSize(el);
    const key = `${token}:${size.join("x")}`;
    if (key === reported) return;
    reported = key;
    report(token, size);
  };
}
