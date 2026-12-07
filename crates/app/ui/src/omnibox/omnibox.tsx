// The address field and its suggestions, in the sidebar or in the top bar. In the top
// bar (`bar`) the suggestions are drawn on the surface over the page, below the field,
// and the page never moves.

import { createEffect, createSignal, For, on, Show } from "solid-js";
import { addressKind, addressParts, shownAddress } from "../app/address";
import { send } from "../app/bridge";
import { escapeRequest, focusAddress, focusPage } from "../app/focus";
import { PuzzleIcon, SearchIcon } from "../components/icons";
import { onPerform } from "../overlays/menu/actions";
import { fieldMenuOpen } from "../overlays/menu/state";
import { openEscapeCard } from "../overlays/sitecard/state";
import { ui } from "../app/store";
import { surfaceDoc } from "../layout/surface";
import { PluginsButton, ShieldButton, SiteButton, ZoomButton } from "./controls";
import { Dropdown } from "./dropdown";
import { type Row, SuggestionList } from "./suggestions";

/** How many frames the escape chord's card waits for the address bar to be laid out
 * (a compact sidebar widening first) before it opens from wherever the bar is. */
const ESCAPE_WAIT_FRAMES = 90;

/** How many frames in a row the sidebar keeps its width before the escape chord's card
 * opens from it: it passes its width once on the way while it glides. */
const ESCAPE_REST_FRAMES = 3;

/** How long the address field may lose the focus to the suggestions on the surface
 * before it counts as lost, in ms: a click there moves the focus to the surface. */
const BLUR_GRACE_MS = 60;

/** Whether `a` and `b` are the same row of the list. */
function sameRow(a: Row, b: Row): boolean {
  if (a.kind === "typed" || b.kind === "typed") return a.kind === "typed" && b.kind === "typed" && a.text === b.text;
  return a.kind === b.kind && a.url === b.url && a.title === b.title && a.tab === b.tab && a.from === b.from;
}

export function Omnibox(props: { bar?: boolean }) {
  let address!: HTMLInputElement;
  let wrap!: HTMLDivElement;
  // The focus went to the surface (a click on a suggestion); the field's state stays.
  let away = false;
  // True while the user types: pushed state must not overwrite their input.
  const [editing, setEditing] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  // Highlighted suggestion, -1 for none (Enter then uses the typed text).
  const [selected, setSelected] = createSignal(-1);
  const [typed, setTyped] = createSignal("");
  // The first row always says what Enter does with the typed text; history, open tabs
  // and the engine's suggestions follow. In a plugin's keyword or prefix mode only that
  // plugin's rows are listed: the typed text is never opened or searched.
  const suggestions = (): Row[] =>
    !editing() || !focused() || typed().trim() === ""
      ? []
      : ui.keyword !== null
        ? ui.suggestions
        : [{ kind: "typed", text: typed().trim() }, ...ui.suggestions];

  // Rows can arrive while one is selected (a plugin's live rows, the engine's): the
  // selection follows its row, or is dropped when the row is gone, so that Enter never
  // acts on a row the user did not select.
  createEffect(
    on(
      suggestions,
      (list, before) => {
        const i = selected();
        const row = before?.[i];
        if (i < 0 || !row) return;
        setSelected(list.findIndex((r) => sameRow(r, row)));
      },
      { defer: true },
    ),
  );

  const clearSuggestions = () => {
    setSelected(-1);
    send({ cmd: "suggest", input: "" });
  };
  const choose = (s: Row) => {
    if (s.kind === "typed") send({ cmd: "navigate", input: s.text });
    // The browser looks the row up in what it listed; the page names only its place.
    else if (s.kind === "plugin") send({ cmd: "choose_suggestion", index: ui.suggestions.indexOf(s) });
    else if (s.tab !== null) send({ cmd: "activate", id: s.tab, focus: true });
    else send({ cmd: "navigate", input: s.url });
    setEditing(false);
    if (away) setFocused(false);
    away = false;
    clearSuggestions();
  };
  const blurred = () => {
    away = false;
    setEditing(false);
    setFocused(false);
    clearSuggestions();
    // The view lost the focus (to the page) while the field had it. Chromium gives the
    // focus back to the field with the next press anywhere in this view, even on the
    // shield or the lock, which would start an edit nobody asked for.
    const doc = address.ownerDocument;
    setTimeout(() => {
      if (doc.activeElement === address && !doc.hasFocus()) address.blur();
    }, 0);
  };

  createEffect(() => {
    const url = ui.url;
    if (!editing()) address.value = shownAddress(url, focused());
  });

  // Only requests made while this field exists: a field mounted later (the address bar
  // moved between the sidebar and the top bar) must not take an old request as its own.
  createEffect(
    on(
      focusAddress,
      () => {
        setEditing(false);
        // Hidden in the compact sidebar, which widens first: the field takes the focus
        // once it is shown (a hidden field refuses it silently).
        if (address.checkVisibility()) address.focus();
        else focusWhenShown = true;
      },
      { defer: true },
    ),
  );
  // The escape chord: the browser's own lock card, opened from this bar's lock (or its
  // leading icon where the page has no lock, such as a new tab) once the bar is laid
  // out in full: a compact sidebar widens first (sidebar.tsx).
  createEffect(
    on(
      escapeRequest,
      () => {
        const view = wrap.ownerDocument.defaultView;
        // A widening sidebar glides to its width, and the browser closes a card when
        // the pages move under it: the card waits until the sidebar has kept the
        // arrangement's width for a few frames.
        let resting = 0;
        const laidOut = () => {
          const field = wrap.querySelector(".omnibox")?.getBoundingClientRect();
          if (!field || field.width <= 0 || field.right > (view?.innerWidth ?? 0)) return false;
          if (props.bar) return true;
          const wide = !ui.compact && view?.innerWidth === ui.arrangement?.sidebar.size;
          resting = wide ? resting + 1 : 0;
          return resting >= ESCAPE_REST_FRAMES;
        };
        let frames = 0;
        const attempt = () => {
          if (!laidOut() && ++frames < ESCAPE_WAIT_FRAMES) {
            requestAnimationFrame(attempt);
            return;
          }
          const icon = wrap.querySelector(".site-button .icon-face") ?? wrap.querySelector(".omnibox > :first-child") ?? wrap;
          openEscapeCard(icon, !!props.bar);
        };
        attempt();
      },
      { defer: true },
    ),
  );
  let focusWhenShown = false;
  createEffect(
    on(
      () => ui.compact,
      (compact) => {
        if (compact || !focusWhenShown) return;
        focusWhenShown = false;
        requestAnimationFrame(() => address.focus());
      },
      { defer: true },
    ),
  );

  const List = (listProps: { listRef?: (el: HTMLElement) => void }) => (
    <SuggestionList rows={suggestions()} selected={selected()} onChoose={choose} onSelect={setSelected} listRef={listProps.listRef} />
  );

  // The browser has just pasted into the field (its menu's "Paste and go").
  onPerform("address.paste_and_go", () => {
    send({ cmd: "navigate", input: address.value });
    setEditing(false);
    clearSuggestions();
  });

  return (
    <div ref={wrap} class="omnibox-wrap">
      {/* Not a label: a label gives the field the focus on a click on any icon in it, or
          next to one. Only the field itself starts editing; a press on the bar's own
          background (its padding, the gaps between icons) leaves the focus where it is. */}
      <div
        class="omnibox"
        classList={{ loading: ui.loading, suggesting: suggestions().length > 0, tinted: ui.settings.addressColours }}
        onMouseDown={(e) => {
          if (e.target === e.currentTarget) e.preventDefault();
        }}
      >
        <Show when={addressKind(ui.url, focused()) !== "search"} fallback={<SearchIcon />}>
          <SiteButton bar={!!props.bar} />
        </Show>
        <Show when={editing() && focused() && ui.keyword}>
          {(name) => (
            <span class="keyword-chip" title={`Typed text goes to ${name()} only`}>
              <PuzzleIcon />
              {name()}
            </span>
          )}
        </Show>
        <div class="address-field" classList={{ drawn: !focused() && addressParts(ui.url).length > 0 }}>
        <input
          ref={address}
          type="text"
          spellcheck={false}
          autocomplete="off"
          placeholder="Search or type a URL"
          aria-label="Address and search bar"
          aria-autocomplete="list"
          aria-expanded={suggestions().length > 0}
          onFocus={() => {
            // Back from the suggestions or a menu on the surface: as it was left.
            if (away || fieldMenuOpen()) {
              away = false;
              return;
            }
            setFocused(true);
            address.value = shownAddress(ui.url, true);
            address.select();
          }}
          onInput={() => {
            setEditing(true);
            setTyped(address.value);
            setSelected(-1);
            send({ cmd: "suggest", input: address.value });
          }}
          onBlur={() => {
            // The focus going to the surface (a click on a suggestion, or on the field's
            // menu) keeps the field as it is until it is clear where the focus went.
            const doc = surfaceDoc();
            if (doc && (fieldMenuOpen() || (props.bar && suggestions().length > 0))) {
              away = true;
              setTimeout(() => {
                if (away && !doc.hasFocus() && !fieldMenuOpen()) blurred();
              }, BLUR_GRACE_MS);
              return;
            }
            blurred();
          }}
          onKeyDown={(e) => {
            const list = suggestions();
            if (e.key === "ArrowDown" && list.length > 0) {
              e.preventDefault();
              setSelected((i) => (i + 1) % list.length);
            } else if (e.key === "ArrowUp" && list.length > 0) {
              e.preventDefault();
              setSelected((i) => (i <= 0 ? list.length - 1 : i - 1));
            } else if (e.key === "Enter") {
              const pick = list[selected()];
              if (pick) return choose(pick);
              // Keyword mode: the first row, or nothing while the plugin has not answered.
              if (ui.keyword !== null) {
                e.preventDefault();
                if (list[0]) choose(list[0]);
                return;
              }
              // Read the input before `setEditing` lets the effect show the current URL.
              send({ cmd: "navigate", input: address.value });
              setEditing(false);
              clearSuggestions();
            } else if (e.key === "Escape") {
              // The first Escape puts the address back; the next gives the page the
              // focus, as nothing is left to undo.
              if (!editing()) return focusPage();
              setEditing(false);
              clearSuggestions();
              address.select();
            }
          }}
        />
        {/* The whole address while the field is not focused: the host as it is, the
            rest dimmed, each piece tinted under the pointer. The field keeps the host as
            its value for screen readers; a press here edits it, as one on the field. */}
        <Show when={!focused() && addressParts(ui.url).length > 0}>
          <div
            class="address-parts"
            aria-hidden="true"
            onMouseDown={(e) => {
              e.preventDefault();
              address.focus();
            }}
            // Native, so that the document's menu handler never sees this element: the
            // field's own menu opens, as for a right-click on the field.
            on:contextmenu={(e) => {
              e.preventDefault();
              e.stopPropagation();
              address.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: e.clientX, clientY: e.clientY }));
            }}
          >
            <For each={addressParts(ui.url)}>
              {(part) => (
                <span class={`address-part part-${part.kind}`} title={part.full}>
                  {part.text}
                </span>
              )}
            </For>
          </div>
        </Show>
        </div>
        <Show when={ui.zoom !== 100}>
          <ZoomButton />
        </Show>
        <Show when={ui.pagePlugins > 0 && !focused()}>
          <PluginsButton bar={!!props.bar} />
        </Show>
        <Show when={ui.settings.adBlocking && ui.shield.applies && !focused()}>
          <ShieldButton bar={!!props.bar} />
        </Show>
      </div>
      <Show when={suggestions().length > 0}>
        <Show when={props.bar} fallback={<List />}>
          <Dropdown wrap={wrap} items={suggestions} list={(ref) => <List listRef={ref} />} />
        </Show>
      </Show>
    </div>
  );
}
