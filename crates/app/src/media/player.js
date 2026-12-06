// SponsorBlock in a YouTube page's main world (docs/adr/0055-sponsorblock.md).
//
// Evaluated by the renderer, never by the page: at document start of a YouTube page in a
// renderer told the feature is on (only the built-ins below are taken; nothing is
// listened to or drawn), or late, when the browser sends segments to a document that
// was created before. The result is `activate(native, data)`, kept by the renderer;
// `activate` starts listening and drawing and returns `control(kind, data)`, through
// which the renderer replaces the segments. Neither is ever stored where the page can
// reach it, and `native` (the renderer's decisions, media::playback) exists only in
// these closures.
//
// The page can see and change the elements this adds to its document (two hosts with
// closed shadow roots), but not reach inside them through `attachShadow`, which is
// taken before its scripts run when this is installed at document start. Events are
// accepted only when the browser made them (`isTrusted`, with the brand checked through
// Event.prototype's own getters, which throw on anything that is not an event), so the
// page cannot press the buttons or the key for the user. Trusted Types (YouTube enforces
// them) forbid assigning HTML text: everything is built with DOM calls and text nodes.
//
// Everything that depends on YouTube's markup is in SELECTORS. When the player is not
// found, nothing breaks: segments are still skipped, notices show in the page's corner,
// and the renderer is told once so the browser can log it.
(function () {
  "use strict";
  const W = window, D = document, FP = Function.prototype;
  const call = FP.call.bind(FP.call);
  const desc = Object.getOwnPropertyDescriptor;
  const get = (proto, name) => desc(proto, name).get;
  const ME = HTMLMediaElement.prototype, EP = Event.prototype, EL = Element.prototype;
  const NP = Node.prototype, HE = HTMLElement.prototype, ET = EventTarget.prototype;
  const timeOf = desc(ME, "currentTime"), mutedOf = desc(ME, "muted");
  const durationOf = get(ME, "duration"), rateOf = get(ME, "playbackRate"), pausedOf = get(ME, "paused");
  const listen = ET.addEventListener;
  const targetOf = get(EP, "target"), typeOf = get(EP, "type");
  const trustedOf = (e) => { try { call(typeOf, e); return e.isTrusted === true; } catch (x) { return false; } };
  const KE = KeyboardEvent.prototype;
  const keyOf = get(KE, "key"), ctrlOf = get(KE, "ctrlKey"), altOf = get(KE, "altKey");
  const metaOf = get(KE, "metaKey"), shiftOf = get(KE, "shiftKey"), repeatOf = get(KE, "repeat");
  const prevent = EP.preventDefault, stop = EP.stopImmediatePropagation, pathOf = EP.composedPath;
  const closest = EL.closest, query = EL.querySelector, matches = EL.matches, attachShadow = EL.attachShadow;
  const setAttr = EL.setAttribute, rect = EL.getBoundingClientRect;
  const classesOf = get(EL, "classList");
  const has = DOMTokenList.prototype.contains, addClass = DOMTokenList.prototype.add;
  const dropClass = DOMTokenList.prototype.remove, toggleClass = DOMTokenList.prototype.toggle;
  const create = Document.prototype.createElement, text = Document.prototype.createTextNode;
  const docQuery = Document.prototype.querySelector;
  const append = NP.appendChild, removeChild = NP.removeChild;
  const parentOf = get(NP, "parentNode"), connected = get(NP, "isConnected"), firstOf = get(NP, "firstChild");
  const textOf = desc(NP, "textContent").set;
  const rootOf = get(Document.prototype, "documentElement");
  const editableOf = get(HE, "isContentEditable"), styleOf = get(HE, "style");
  const setProp = CSSStyleDeclaration.prototype.setProperty;
  const Sheet = CSSStyleSheet, replaceSync = CSSStyleSheet.prototype.replaceSync;
  const adopt = desc(ShadowRoot.prototype, "adoptedStyleSheets").set;
  const Observer = MutationObserver, observe = MutationObserver.prototype.observe;
  const later = W.setTimeout, cancel = W.clearTimeout;
  const parse = JSON.parse, isArray = Array.isArray, toFixed = Number.prototype.toFixed;
  const floor = Math.floor, max = Math.max, min = Math.min, abs = Math.abs, clockNow = Date.now;
  const nodeTypeOf = get(NP, "nodeType");
  const str = String, pad = String.prototype.padStart;

  // YouTube's markup, in one place. Each entry is tried in order.
  const SELECTORS = {
    player: "#movie_player, .html5-video-player",
    video: "#movie_player video, .html5-video-player video",
    bar: ".ytp-progress-bar",
    list: ".ytp-progress-list",
    controls: ".ytp-chrome-bottom",
  };
  const AD_CLASS = "ad-showing", HIDDEN_CLASS = "ytp-autohide";
  // How long notices stay (ms): the extension's default for a skip, longer for the
  // highlight; an offer stays while its segment plays.
  const SKIPPED_MS = 4000, HIGHLIGHT_MS = 8000;
  // A whole-video label also shows this long after the segments arrive, controls or not.
  const LABEL_MS = 6000;

  const CSS = `
:host { all: initial; }
.bar { position: absolute; inset: 0; pointer-events: none; }
.seg { position: absolute; top: 0; bottom: 0; background: var(--c); opacity: .7; }
.poi { position: absolute; top: -1px; bottom: -1px; width: 3px; margin-left: -1px; background: var(--c); border-radius: 1px; }
.stack { position: absolute; right: 12px; bottom: var(--lift, 72px); display: flex; flex-direction: column;
  align-items: flex-end; gap: 8px; pointer-events: none; z-index: 70;
  transition: bottom .2s cubic-bezier(.2, 0, 0, 1); }
.stack.low { bottom: 16px; }
.stack.corner { position: fixed; right: 16px; bottom: 16px; z-index: 2147483647; }
.label { position: absolute; left: 12px; bottom: var(--lift, 72px); pointer-events: none; z-index: 70;
  transition: opacity .2s ease, bottom .2s cubic-bezier(.2, 0, 0, 1); }
.label.low { opacity: 0; }
.pill, .notice { display: flex; align-items: center; gap: 8px; box-sizing: border-box; max-width: min(420px, 70vw);
  font: 500 13px/18px "YouTube Noto", Roboto, Arial, Helvetica, sans-serif; color: #fff;
  background: rgba(28, 28, 28, .9); border-radius: 18px; text-shadow: none; }
.pill { padding: 5px 12px 5px 10px; }
.notice { position: relative; overflow: hidden; padding: 4px 4px 4px 12px; min-height: 36px; pointer-events: auto;
  box-shadow: 0 4px 16px rgba(0, 0, 0, .35); animation: rise .22s cubic-bezier(.2, 0, 0, 1); }
.dot { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--c); }
.words { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.words b { font-weight: 500; color: rgba(255, 255, 255, .7); }
button { all: unset; box-sizing: border-box; height: 28px; padding: 0 12px; border-radius: 14px; cursor: pointer;
  font: 500 13px/28px "YouTube Noto", Roboto, Arial, Helvetica, sans-serif; color: #fff; white-space: nowrap;
  background: rgba(255, 255, 255, .1); transition: background .1s ease; }
button:hover { background: rgba(255, 255, 255, .2); }
button:active { background: rgba(255, 255, 255, .28); }
button:focus-visible { outline: 2px solid #fff; outline-offset: 1px; }
button.close { width: 28px; padding: 0; text-align: center; background: transparent; color: rgba(255, 255, 255, .7); }
button.close:hover { background: rgba(255, 255, 255, .1); color: #fff; }
kbd { font: 500 11px/16px "YouTube Noto", Roboto, Arial, sans-serif; color: rgba(255, 255, 255, .7);
  border: 1px solid rgba(255, 255, 255, .3); border-radius: 4px; padding: 0 4px; margin-left: 6px; }
.timer { position: absolute; left: 0; right: 0; bottom: 0; height: 2px; background: var(--c); opacity: .8;
  transform-origin: left; animation: drain var(--ms, 4000ms) linear forwards; }
.notice:hover .timer, .notice:focus-within .timer { animation-play-state: paused; }
@keyframes rise { from { opacity: 0; transform: translateY(8px); } }
@keyframes drain { to { transform: scaleX(0); } }
.still *, .still { animation: none !important; transition: none !important; }
.still .timer { display: none; }
@media (prefers-reduced-motion: reduce) {
  * { animation: none !important; transition: none !important; }
  .timer { display: none; }
}`;

  /** Starts SponsorBlock in this document; returns the renderer's control function. */
  return function activate(native, first) {
    let data = { segments: [], reducedMotion: false };
    let media = null; // the element playing the marked video, once known
    let last = null, moved = 2; // 0 playing, 1 seek, 2 start (media::playback::Moved)
    let ownSeek = -1, weMuted = false, timer = 0, hideTimer = 0, checkTimer = 0, noPlayerSent = false;
    let shown = null; // { kind, index, el }
    let labelUntil = 0;

    const sheet = new Sheet();
    call(replaceSync, sheet, CSS);
    const host = (cls) => {
      const el = call(create, D, "div");
      call(setAttr, el, "data-sponsorblock", cls);
      const root = call(attachShadow, el, { mode: "closed" });
      call(adopt, root, [sheet]);
      return { el, root };
    };
    const node = (tag, cls, parent) => {
      const el = call(create, D, tag);
      if (cls) call(setAttr, el, "class", cls);
      if (parent) call(append, parent, el);
      return el;
    };
    const words = (el, value) => call(textOf, el, value);
    const css = (el, name, value) => call(setProp, call(styleOf, el), name, value);
    const classes = (el) => call(classesOf, el);

    const barParts = host("bar"), uiParts = host("player");
    const barHost = barParts.el, uiHost = uiParts.el;
    const bar = node("div", "bar", barParts.root);
    const stack = node("div", "stack", uiParts.root);
    const label = node("div", "label low", uiParts.root);

    const ask = (kind, a, b, c, d, e) => {
      let out;
      try { out = native(kind, a, b, c, d, e); } catch (x) { return null; }
      if (typeof out !== "string") return null;
      try { return parse(out); } catch (x) { return null; }
    };
    const moment = (el) => ({ t: call(timeOf.get, el), d: call(durationOf, el), m: call(mutedOf.get, el) });
    const playerOf = (el) => { try { return call(closest, el, SELECTORS.player); } catch (x) { return null; } };
    const isAd = (player) => player !== null && call(has, classes(player), AD_CLASS);

    // ----- The progress bar --------------------------------------------------------
    const clock = (s) => {
      const t = max(0, floor(s)), h = floor(t / 3600), m = floor((t % 3600) / 60), sec = call(pad, str(t % 60), 2, "0");
      return h > 0 ? h + ":" + call(pad, str(m), 2, "0") + ":" + sec : m + ":" + sec;
    };
    const drawBar = (duration) => {
      let child;
      while ((child = call(firstOf, bar)) !== null) call(removeChild, bar, child);
      if (!(duration > 0) || duration === Infinity) return;
      const segs = data.segments;
      for (let i = 0; i < segs.length; i++) {
        const s = segs[i];
        if (s.action === "full") continue;
        const left = min(100, (s.start / duration) * 100);
        const el = node("div", s.action === "poi" ? "poi" : "seg", bar);
        css(el, "--c", s.colour);
        css(el, "left", call(toFixed, left, 4) + "%");
        if (s.action !== "poi") css(el, "width", call(toFixed, max(0, min(100 - left, ((s.end - s.start) / duration) * 100)), 4) + "%");
      }
    };
    let drawnFor = -1;
    const fullLabel = () => {
      let child;
      while ((child = call(firstOf, label)) !== null) call(removeChild, label, child);
      const segs = data.segments;
      for (let i = 0; i < segs.length; i++) {
        if (segs[i].action !== "full") continue;
        const pill = node("div", "pill", label);
        const dot = node("span", "dot", pill);
        css(dot, "--c", segs[i].colour);
        words(node("span", "words", pill), segs[i].fullLabel);
        return;
      }
    };

    // ----- Placement in the player -------------------------------------------------
    // Without segments (the feature turned off, a video without any) nothing of ours is
    // in the page, and nothing puts it back.
    const idle = () => data.segments.length === 0;
    const place = () => {
      if (media === null || idle()) return;
      const player = playerOf(media);
      if (player === null) {
        if (!noPlayerSent) { noPlayerSent = true; ask("noplayer"); }
        call(addClass, classes(stack), "corner");
        if (call(parentOf, uiHost) !== call(rootOf, D)) call(append, call(rootOf, D), uiHost);
        return;
      }
      call(dropClass, classes(stack), "corner");
      if (call(parentOf, uiHost) !== player) call(append, player, uiHost);
      const barEl = call(query, player, SELECTORS.bar);
      if (barEl !== null) {
        if (call(parentOf, barHost) !== barEl) call(append, barEl, barHost);
        // The segments follow the first progress list's height and offset (YouTube
        // thickens it on hover); the host spans the whole bar's width.
        const list = call(query, barEl, SELECTORS.list);
        const b = call(rect, barEl), l = list !== null ? call(rect, list) : null;
        css(barHost, "position", "absolute");
        css(barHost, "left", "0");
        css(barHost, "right", "0");
        css(barHost, "top", (l !== null && l.height > 0 ? l.top - b.top : 0) + "px");
        css(barHost, "height", (l !== null && l.height > 0 ? l.height : b.height) + "px");
        css(barHost, "z-index", "40");
        css(barHost, "pointer-events", "none");
      }
      const hidden = call(has, classes(player), HIDDEN_CLASS);
      call(toggleClass, classes(stack), "low", hidden);
      call(toggleClass, classes(label), "low", hidden && clockNow() >= labelUntil);
      const controls = call(query, player, SELECTORS.controls);
      if (controls !== null && !hidden) {
        const p = call(rect, player), c = call(rect, controls);
        const lift = c.height > 0 ? max(16, p.bottom - c.top + 12) : 72;
        css(stack, "--lift", lift + "px");
        css(label, "--lift", lift + "px");
      }
      const d = call(durationOf, media);
      if (d !== drawnFor) {
        // Not while the element plays something else (an ad, the next video before its
        // segments came).
        drawnFor = d;
        const r = ask("ours", d);
        drawBar(r !== null && r.ours === true ? d : 0);
      }
    };
    // The element that plays the marked video, found before it plays (segments are
    // drawn as soon as they arrive) or when it gets a new medium.
    const claim = (el) => {
      const r = ask("ours", call(durationOf, el));
      if (r === null || r.ours !== true) return;
      if (media !== el) { media = el; drawnFor = -1; watch(); }
      place();
    };
    const findMedia = () => {
      if (media !== null && call(connected, media)) { place(); return; }
      let el = null;
      try { el = call(docQuery, D, SELECTORS.video); } catch (x) { el = null; }
      if (el !== null) claim(el);
    };
    // YouTube redraws parts of its player (theatre and fullscreen modes, its own
    // updates): check the placement again shortly after it changes, at most four times
    // a second.
    const soon = () => { if (checkTimer === 0) checkTimer = call(later, W, () => { checkTimer = 0; place(); }, 250); };
    const watcher = new Observer(soon);
    let watched = null;
    const watch = () => {
      const player = media === null ? null : playerOf(media);
      if (player === null || player === watched) return;
      watched = player;
      try { call(observe, watcher, player, { attributes: true, attributeFilter: ["class"], childList: true, subtree: true }); } catch (x) { /* nothing to watch */ }
    };

    // ----- Notices -----------------------------------------------------------------
    const hide = () => {
      if (hideTimer !== 0) { call(cancel, W, hideTimer); hideTimer = 0; }
      if (shown !== null) { try { call(removeChild, stack, shown.el); } catch (x) { /* already gone */ } shown = null; }
    };
    const act = (kind, index) => {
      if (media === null) return;
      const now = moment(media);
      apply(ask(kind, index, now.t, now.d, now.m), media);
    };
    const button = (parent, caption, onPress, key) => {
      const b = node("button", "", parent);
      words(b, caption);
      if (key) words(node("kbd", "", b), key);
      call(listen, b, "click", (e) => {
        if (!trustedOf(e)) return;
        call(stop, e);
        onPress();
      });
      return b;
    };
    /** The notice's primary action, also bound to Enter. */
    let primary = null;
    const show = (kind, index) => {
      const s = data.segments[index];
      if (s === undefined) return;
      hide();
      const el = node("div", "notice", null);
      call(setAttr, el, "role", kind === "offer" || kind === "highlight" ? "alert" : "status");
      const dot = node("span", "dot", el);
      css(dot, "--c", s.colour);
      css(el, "--c", s.colour);
      const line = node("span", "words", el);
      let caption = null;
      let ms = 0;
      if (kind === "skipped") {
        words(node("b", "", line), "Skipped: ");
        call(append, line, call(text, D, s.label));
        caption = "Undo"; primary = () => act("undo", index); ms = SKIPPED_MS;
      } else if (kind === "muted") {
        words(node("b", "", line), "Muted: ");
        call(append, line, call(text, D, s.label));
        caption = "Unmute"; primary = () => act("undo", index); ms = SKIPPED_MS;
      } else if (kind === "offer") {
        words(line, s.label + " · " + clock(s.start) + "–" + clock(s.end));
        caption = s.action === "mute" ? "Mute" : "Skip"; primary = () => act("act", index);
      } else if (kind === "highlight") {
        words(line, "Highlight at " + clock(s.start));
        caption = "Jump to it"; primary = () => act("act", index); ms = HIGHLIGHT_MS;
      } else {
        return;
      }
      const press = primary;
      button(el, caption, () => press(), "Enter");
      const close = button(el, "✕", () => {
        if (kind === "offer") ask("dismiss", index);
        hide();
      });
      call(setAttr, close, "class", "close");
      call(setAttr, close, "aria-label", "Close");
      if (ms > 0) {
        const bar = node("span", "timer", el);
        css(bar, "--ms", ms + "ms");
        // Hovering or focusing the notice keeps it (the drain pauses with it).
        let left = ms, since = 0;
        const arm = () => { if (hideTimer === 0) { since = clockNow(); hideTimer = call(later, W, hide, left); } };
        const hold = () => { if (hideTimer !== 0) { call(cancel, W, hideTimer); hideTimer = 0; left = max(500, left - (clockNow() - since)); } };
        call(listen, el, "mouseenter", (e) => { if (trustedOf(e)) hold(); });
        call(listen, el, "mouseleave", (e) => { if (trustedOf(e)) arm(); });
        arm();
      }
      call(append, stack, el);
      shown = { kind, index, el };
    };

    // ----- Decisions ---------------------------------------------------------------
    const tick = (el) => {
      const player = playerOf(el);
      const now = moment(el);
      const r = ask("tick", now.t, now.d, now.m, moved, isAd(player));
      moved = 0;
      if (r !== null && r.ours === true && media !== el) { media = el; drawnFor = -1; watch(); }
      apply(r, el);
      if (media === el) place();
    };
    const apply = (r, el) => {
      if (r === null || typeof r !== "object") return;
      if (typeof r.mute === "boolean") { weMuted = r.mute; call(mutedOf.set, el, r.mute); }
      if (typeof r.seek === "number") { ownSeek = r.seek; call(timeOf.set, el, r.seek); }
      if (typeof r.withdraw === "number" && shown !== null && shown.index === r.withdraw) hide();
      if (r.notice !== null && typeof r.notice === "object") show(r.notice.kind, r.notice.index);
      if (timer !== 0) { call(cancel, W, timer); timer = 0; }
      if (typeof r.wake === "number" && !call(pausedOf, el)) {
        const delay = (r.wake / max(call(rateOf, el), 0.0625)) * 1000 + 15;
        timer = call(later, W, () => { timer = 0; if (last === el) tick(el); }, delay);
      }
    };
    const mediaTarget = (e) => {
      if (!trustedOf(e)) return null;
      const el = call(targetOf, e);
      try { call(durationOf, el); return el; } catch (x) { return null; }
    };
    // Only the element playing the marked video counts once it is known (thumbnails
    // play previews in other elements).
    const counts = (el) => media === null || el === media || !call(connected, media);

    call(listen, W, "timeupdate", (e) => {
      const el = mediaTarget(e);
      if (el === null || !counts(el)) return;
      if (el !== last) { last = el; moved = 2; }
      if (!idle()) tick(el);
    }, true);
    call(listen, W, "seeking", (e) => {
      const el = mediaTarget(e);
      if (el === null || el !== last) return;
      const own = ownSeek >= 0 && abs(call(timeOf.get, el) - ownSeek) < 0.05;
      ownSeek = -1;
      if (!own) moved = max(moved, 1);
    }, true);
    call(listen, W, "seeked", (e) => {
      const el = mediaTarget(e);
      if (el !== null && el === last) tick(el);
    }, true);
    const restart = (e) => {
      const el = mediaTarget(e);
      if (el !== null && el === last) { moved = 2; drawnFor = -1; }
    };
    call(listen, W, "emptied", restart, true);
    call(listen, W, "loadstart", restart, true);
    const metadata = (e) => {
      const el = mediaTarget(e);
      if (el === null) return;
      if (el === media) place();
      else if (media === null || !call(connected, media)) claim(el);
    };
    call(listen, W, "durationchange", metadata, true);
    call(listen, W, "loadedmetadata", metadata, true);
    call(listen, W, "volumechange", (e) => {
      const el = mediaTarget(e);
      if (el === null || el !== last || !weMuted || call(mutedOf.get, el)) return;
      weMuted = false;
      apply(ask("unmuted"), el);
    }, true);
    // Enter acts on the notice that shows: skip, undo, unmute, jump. Not while typing,
    // not on a button or link of the page (Enter presses those), not with modifiers.
    call(listen, W, "keydown", (e) => {
      if (shown === null || primary === null || !trustedOf(e)) return;
      if (call(keyOf, e) !== "Enter" || call(repeatOf, e) || call(ctrlOf, e) || call(altOf, e) || call(metaOf, e) || call(shiftOf, e)) return;
      const path = call(pathOf, e);
      const target = isArray(path) && path.length > 0 ? path[0] : null;
      if (target === uiHost) return; // our own focused button handles it
      if (target !== null && target !== W && target !== D && call(nodeTypeOf, target) === 1) {
        try {
          if (call(matches, target, "input, textarea, select, button, a[href], [role=button], [role=link], [role=textbox], [role=combobox]")) return;
          if (target instanceof HTMLElement && call(editableOf, target)) return;
        } catch (x) { return; }
      }
      call(prevent, e);
      call(stop, e);
      const press = primary;
      press();
    }, true);

    const take = (json) => {
      let next;
      try { next = parse(json); } catch (x) { return; }
      if (next === null || typeof next !== "object" || !isArray(next.segments)) return;
      hide();
      primary = null;
      data = next;
      drawnFor = -1;
      call(toggleClass, classes(stack), "still", data.reducedMotion === true);
      call(toggleClass, classes(label), "still", data.reducedMotion === true);
      fullLabel();
      labelUntil = clockNow() + LABEL_MS;
      call(later, W, () => place(), LABEL_MS + 50);
      if (data.segments.length === 0) {
        // Off, or another video: nothing of ours stays in the page.
        drawBar(0);
        const detach = (el) => { const p = call(parentOf, el); if (p !== null) call(removeChild, p, el); };
        detach(barHost);
        detach(uiHost);
        return;
      }
      findMedia();
      if (last !== null) moved = 2;
    };
    take(first);
    return function control(kind, json) {
      if (kind === "segments") take(json);
      else if (kind === "apply" && last !== null) { try { apply(parse(json), last); } catch (x) { /* nothing to undo */ } }
    };
  };
})()
