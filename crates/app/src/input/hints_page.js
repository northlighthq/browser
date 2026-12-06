// Link hints in a page (see `hints.rs`). Runs in an isolated world of the page's main
// frame, which the page's scripts can neither see nor change; the browser calls the
// functions below through DevTools while hints are shown, and `remove` takes every
// trace out of the page's document. The labels live in a closed shadow root, styled
// through the CSSOM only (never a style attribute or a style sheet), so a page's
// Content-Security-Policy and style sheets do not affect them.
globalThis.__linkHints ??= (() => {
  // What can be clicked or typed into.
  const SELECTOR = [
    "a[href]", "area[href]", "button", "input:not([type=hidden])", "select", "textarea", "summary",
    "label[for]", "video[controls]", "audio[controls]", "[contenteditable='']", "[contenteditable='true']",
    "[onclick]", "[tabindex]:not([tabindex='-1'])",
    ...["button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "option", "treeitem"].map((r) => `[role='${r}']`),
  ].join(",");
  const TYPED = /^(text|search|email|url|tel|password|number|date|datetime-local|month|week|time)$/;

  let state = null;

  const css = (el, properties) => {
    for (const [name, value] of Object.entries(properties)) el.style.setProperty(name, value, "important");
  };
  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi);
  const editable = (el) =>
    el.isContentEditable || el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && TYPED.test(el.type || "text"));
  const box = (el) => {
    const w = innerWidth, h = innerHeight;
    return [...el.getClientRects()].find((r) => r.width > 0 && r.height > 0 && r.bottom > 0 && r.right > 0 && r.top < h && r.left < w);
  };
  // Whether a point of `el` is on top there, not covered by another element.
  const onTop = (el, r) => {
    const w = innerWidth, h = innerHeight;
    for (const [x, y] of [[r.left + r.width / 2, r.top + r.height / 2], [r.left + 3, r.top + 3]]) {
      const hit = document.elementFromPoint(clamp(x, 0, w - 1), clamp(y, 0, h - 1));
      if (hit && (hit === el || el.contains(hit) || (hit.tagName === "LABEL" && hit.control === el))) return true;
    }
    return false;
  };

  /** Finds the targets on screen, at most `max`, and keeps them; returns how many. */
  function collect(max) {
    remove();
    const targets = [];
    for (const el of document.querySelectorAll(SELECTOR)) {
      if (targets.length >= max) break;
      if (el.disabled || el.closest("[inert], [aria-hidden='true']")) continue;
      const r = box(el);
      if (!r || getComputedStyle(el).visibility === "hidden" || !onTop(el, r)) continue;
      // A target inside another at the same place (a button in a link) is one target.
      const last = targets.at(-1);
      if (last && last.contains(el) && Math.abs(box(last).left - r.left) < 4 && Math.abs(box(last).top - r.top) < 4) continue;
      targets.push(el);
    }
    state = { targets, host: null, spans: [], frame: 0 };
    return targets.length;
  }

  // Places each label at its target's top left corner, inside the viewport.
  function place() {
    if (!state) return;
    state.frame = 0;
    state.targets.forEach((el, i) => {
      const r = box(el);
      const span = state.spans[i];
      if (!span) return;
      if (!r) return css(span, { visibility: "hidden" });
      const x = clamp(r.left - 4, 0, innerWidth - 24), y = clamp(r.top - 4, 0, innerHeight - 18);
      css(span, { visibility: "visible", left: `${Math.round(x)}px`, top: `${Math.round(y)}px` });
    });
  }
  const follow = () => {
    if (state && !state.frame) state.frame = requestAnimationFrame(place);
  };
  const cancel = () => remove();

  /** Draws `labels` (one per target, in order) in the browser's `colours`. */
  function show(labels, colours) {
    if (!state) return false;
    const host = document.createElement("link-hints");
    // Nothing of the page's styles reaches the labels' box, and it takes no input.
    css(host, { all: "initial", position: "fixed", inset: "0", "z-index": "2147483647", "pointer-events": "none", contain: "strict" });
    const root = host.attachShadow({ mode: "closed" });
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    state.spans = state.targets.map((_, i) => {
      const span = document.createElement("span");
      const typed = document.createElement("span");
      const rest = document.createElement("span");
      rest.textContent = (labels[i] || "").toUpperCase();
      span.append(typed, rest);
      css(span, {
        position: "absolute", display: "inline-flex", "align-items": "center", height: "16px", padding: "0 5px",
        "border-radius": "5px", background: colours.accent, color: colours.ink,
        "box-shadow": `0 0 0 1px ${colours.ring}, 0 2px 6px ${colours.shadow}`,
        font: "700 11px/16px ui-monospace, 'SF Mono', 'DejaVu Sans Mono', monospace", "letter-spacing": "0.06em",
        "white-space": "nowrap", "will-change": "transform, opacity",
      });
      css(typed, { opacity: "0.55" });
      root.append(span);
      return span;
    });
    state.labels = labels.map((l) => l || "");
    state.host = host;
    place();
    document.documentElement.append(host);
    // A short rise and fade, on the compositor only; with reduced motion, a fade.
    const frames = reduced ? [{ opacity: 0 }, { opacity: 1 }] : [{ opacity: 0, transform: "translateY(3px) scale(0.86)" }, { opacity: 1, transform: "none" }];
    for (const span of state.spans) span.animate(frames, { duration: reduced ? 90 : 160, easing: "cubic-bezier(0.2, 1.2, 0.32, 1)" });
    addEventListener("scroll", follow, { capture: true, passive: true });
    addEventListener("resize", follow, { passive: true });
    addEventListener("pointerdown", cancel, { capture: true, passive: true });
    return true;
  }

  /** Dims what was typed in matching labels and hides the others. */
  function filter(typed) {
    if (!state?.host) return 0;
    let left = 0;
    state.spans.forEach((span, i) => {
      const label = state.labels[i];
      const match = label.startsWith(typed);
      left += match;
      const [done, rest] = span.children;
      done.textContent = match ? typed.toUpperCase() : "";
      rest.textContent = (match ? label.slice(typed.length) : label).toUpperCase();
      css(span, { opacity: match ? "1" : "0", transform: match ? "none" : "scale(0.9)", transition: "opacity 90ms ease, transform 90ms ease" });
    });
    return left;
  }

  /** Takes the labels and the kept targets out; the page is as it was. */
  function remove() {
    if (state?.frame) cancelAnimationFrame(state.frame);
    state?.host?.remove();
    removeEventListener("scroll", follow, { capture: true });
    removeEventListener("resize", follow);
    removeEventListener("pointerdown", cancel, { capture: true });
    state = null;
  }

  // Events a pointer would send, for pages that listen to presses rather than clicks.
  function press(el) {
    const r = box(el) || el.getBoundingClientRect();
    const at = { bubbles: true, cancelable: true, composed: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2, button: 0 };
    el.dispatchEvent(new PointerEvent("pointerover", at));
    el.dispatchEvent(new MouseEvent("mouseover", at));
    el.dispatchEvent(new PointerEvent("pointerdown", { ...at, buttons: 1, isPrimary: true, pointerType: "mouse" }));
    el.dispatchEvent(new MouseEvent("mousedown", { ...at, buttons: 1 }));
    el.focus?.({ preventScroll: true });
    el.dispatchEvent(new PointerEvent("pointerup", { ...at, isPrimary: true, pointerType: "mouse" }));
    el.dispatchEvent(new MouseEvent("mouseup", at));
    el.click();
  }

  /**
   * Acts on target `index`: a field takes the focus, anything else is pressed. With
   * `newTab`, a link is not followed: its address is returned for the browser to open.
   */
  function choose(index, newTab) {
    const el = state?.targets[index];
    remove();
    if (!el?.isConnected) return { done: "gone" };
    const link = el.closest("a[href], area[href]");
    if (newTab && link?.href) return { open: String(link.href) };
    if (editable(el)) {
      el.focus({ preventScroll: false });
      return { done: "focused" };
    }
    if (el.tagName === "SELECT") {
      el.focus();
      try {
        el.showPicker();
      } catch {}
      return { done: "focused" };
    }
    press(el);
    return { done: "pressed" };
  }

  return { collect, show, filter, choose, remove };
})();
