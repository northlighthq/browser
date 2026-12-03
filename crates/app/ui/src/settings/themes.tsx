// Themes in Settings, Appearance: the gallery of installed themes, each drawn in its
// own colours, the accent swatches, the editor of the user's overrides with the rules
// checked as values are typed, and the export of the look as a theme.json.
//
// Colours reach these elements only as custom properties set through the CSSOM, as
// `applyLook` sets the theme's (the page's Content-Security-Policy forbids inline
// styles, not this); the values are written by the browser from typed values.

import { createEffect, createSignal, For, Index, Show } from "solid-js";
import type { Accent } from "../bindings/Accent";
import type { UiToken } from "../bindings/UiToken";
import { ask, send } from "../app/bridge";
import { ui } from "../app/store";

/** A message from the browser as a sentence. */
const sentence = (text: string) => (text ? text.charAt(0).toUpperCase() + text.slice(1) + (/[.!?]$/.test(text) ? "" : ".") : text);

/**
 * Gives `el` a look's custom properties. A radius the look leaves unset is made
 * invalid, so the preview's own fallback shows rather than the window's radius.
 */
function setLook(el: HTMLElement, properties: [string, string][]) {
  const names = new Set<string>();
  for (const [name, value] of properties) {
    el.style.setProperty(name, value);
    names.add(name);
  }
  for (const size of ["s", "m", "l"]) {
    if (!names.has(`--radius-${size}`)) el.style.setProperty(`--radius-${size}`, "initial");
  }
}

/** A small window drawn in a theme's colours: a sidebar with tabs and a card. */
function ThemePreview(props: { properties: [string, string][] }) {
  return (
    <div class="theme-preview" aria-hidden="true" ref={(el) => createEffect(() => setLook(el, props.properties))}>
      <div class="theme-preview-sidebar">
        <span class="theme-preview-row active" />
        <span class="theme-preview-row" />
        <span class="theme-preview-row" />
      </div>
      <div class="theme-preview-card">
        <span class="theme-preview-line" />
        <span class="theme-preview-line faint" />
        <span class="theme-preview-button" />
      </div>
    </div>
  );
}

/** The installed themes, each as choosing it would show it now, the user's changes included. */
export function ThemeGallery() {
  const [refusal, setRefusal] = createSignal("");
  const choose = (id: string) =>
    ask({ cmd: "choose_theme", id })
      .then(() => setRefusal(""))
      .catch((e: Error) => setRefusal(sentence(e.message)));
  return (
    <div class="setting column theme-setting">
      <div class="theme-gallery" role="radiogroup" aria-label="Theme">
        <For each={ui.themes?.installed ?? []}>
          {(card) => (
            <button
              class="theme-card"
              classList={{ selected: ui.theme.id === card.id, refused: card.refusal !== null }}
              role="radio"
              aria-checked={ui.theme.id === card.id}
              data-theme={card.id}
              title={card.refusal ? sentence(card.refusal) : card.name}
              onClick={() => choose(card.id)}
            >
              <ThemePreview properties={card.properties} />
              <span class="theme-card-name">{card.name}</span>
            </button>
          )}
        </For>
      </div>
      <Show when={refusal()}>
        <span class="setting-error" role="alert">
          {refusal()}
        </span>
      </Show>
    </div>
  );
}

const SWATCH_LABELS: Record<Accent, string> = {
  theme: "The theme's own",
  blue: "Blue",
  green: "Green",
  purple: "Purple",
  orange: "Orange",
  pink: "Pink",
  graphite: "Graphite",
};

/** A token's value as the editor shows it, from its `theme.json` text. */
function shownText(value: string | null): string {
  if (value === null) return "";
  const parsed: unknown = JSON.parse(value);
  return Array.isArray(parsed) ? parsed.join(", ") : String(parsed);
}

/** The theme's own accent in the variant shown, `#rrggbb`. */
const themeAccent = () => shownText(ui.themes?.tokens.find((t) => t.name === "accent")?.themeValue ?? null);

/** The accent colours as swatches: the theme's own first, then the browser's. */
export function AccentSwatches() {
  const swatches = () => [{ accent: "theme" as Accent, colour: themeAccent() }, ...(ui.themes?.swatches ?? [])];
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Accent colour</span>
        <span class="setting-note">Selections, switches and highlights</span>
      </span>
      <div class="accent-swatches" role="radiogroup" aria-label="Accent colour">
        <Index each={swatches()}>
          {(s) => (
            <button
              class="accent-swatch"
              classList={{ selected: ui.settings.accent === s().accent }}
              data-accent={s().accent}
              role="radio"
              aria-checked={ui.settings.accent === s().accent}
              aria-label={SWATCH_LABELS[s().accent]}
              title={SWATCH_LABELS[s().accent]}
              ref={(el) => createEffect(() => el.style.setProperty("--swatch", s().colour))}
              onClick={() => send({ cmd: "set_appearance", accent: s().accent, density: null, corners: null, glass: null })}
            />
          )}
        </Index>
      </div>
    </div>
  );
}

/**
 * `text` as the `theme.json` value of `token`, or `null` while it is not a whole value
 * yet (a colour still being typed). The browser checks it again, and the rules.
 */
function complete(token: UiToken, text: string): string | null {
  const t = text.trim();
  switch (token.kind) {
    case "colour":
      return /^#([0-9a-f]{6}|[0-9a-f]{8})$/i.test(t) ? JSON.stringify(t.toLowerCase()) : null;
    case "number":
      return /^-?\d+(\.\d+)?$/.test(t) ? String(Number(t)) : null;
    case "curve": {
      const parts = t.split(",").map((p) => p.trim());
      return parts.length === 4 && parts.every((p) => /^-?\d+(\.\d+)?$/.test(p)) ? `[${parts.map(Number).join(",")}]` : null;
    }
    default:
      return t ? JSON.stringify(t) : null;
  }
}

/** How to write a value of `token`, for text that is not one. */
function hint(token: UiToken): string {
  switch (token.kind) {
    case "colour":
      return "Write a colour as #rrggbb or #rrggbbaa.";
    case "number":
      return token.range ? `Write a number from ${token.range[0]} to ${token.range[1]}.` : "Write a number.";
    case "curve":
      return "Write the curve as four numbers: x1, y1, x2, y2.";
    default:
      return "Write the name of an installed font family.";
  }
}

/**
 * One token of the editor. Colours, numbers and curves are sent as soon as they are
 * whole values, so the window shows them as they are typed; a font only on Enter or
 * when the field is left, since every part of a name is a name. A refused value stays
 * in the field with the browser's reason, which names the variant, the token and the
 * rule (a changed ground can break the contrast of a text token), and is not applied.
 */
function TokenRow(props: { token: UiToken }) {
  const [draft, setDraft] = createSignal<string | null>(null);
  const [error, setError] = createSignal("");
  const shown = () => draft() ?? shownText(props.token.value);
  const apply = (value: string | null) =>
    ask({ cmd: "set_theme_override", light: ui.light, token: props.token.name, value })
      .then(() => setError(""))
      .catch((e: Error) => setError(sentence(e.message)));
  const commit = () => {
    const text = draft();
    if (text === null) return;
    const value = complete(props.token, text);
    if (value === null) return setError(hint(props.token));
    if (props.token.kind === "font") apply(value);
    // Applied values show as the browser writes them; refused ones stay to be fixed.
    if (!error()) setDraft(null);
  };
  return (
    <div class="token-row" data-token={props.token.name}>
      <span class="token-name">{props.token.name}</span>
      <span
        class="token-swatch"
        classList={{ none: props.token.kind !== "colour" }}
        ref={(el) =>
          createEffect(() => {
            const value = complete(props.token, shown());
            if (props.token.kind === "colour" && value) el.style.setProperty("--swatch", JSON.parse(value));
          })
        }
      />
      <input
        class="token-input"
        value={shown()}
        placeholder={props.token.kind === "number" ? "Each element's own" : ""}
        aria-label={props.token.name}
        aria-invalid={error() !== ""}
        spellcheck={false}
        onInput={(e) => {
          const text = e.currentTarget.value;
          setDraft(text);
          const value = complete(props.token, text);
          if (value === null) return;
          if (props.token.kind !== "font") apply(value);
          else setError("");
        }}
        onBlur={commit}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") commit();
          else if (e.key === "Escape") {
            setDraft(null);
            setError("");
          }
        }}
      />
      <Show when={props.token.overridden} fallback={<span />}>
        <button
          class="button token-reset"
          title={`Back to the theme's ${shownText(props.token.themeValue) || "default"}`}
          onClick={() => {
            setDraft(null);
            apply(null);
          }}
        >
          Reset
        </button>
      </Show>
      <Show when={error()}>
        <span class="setting-error token-error" role="alert">
          {error()}
        </span>
      </Show>
    </div>
  );
}

/** The editor's groups of tokens; density has its own control above. */
const GROUPS: { title: string; has: (t: UiToken) => boolean }[] = [
  { title: "Colours", has: (t) => t.kind === "colour" && !t.name.startsWith("tint-") },
  { title: "Workspace and group colours", has: (t) => t.name.startsWith("tint-") },
  { title: "Shape, glass and shadow", has: (t) => t.kind === "number" },
  { title: "Motion and type", has: (t) => t.kind === "curve" || t.kind === "font" },
];

/** Exports the look as a theme.json in the download folder. */
function ExportTheme() {
  const [name, setName] = createSignal("");
  const [error, setError] = createSignal("");
  const exportTheme = () =>
    ask({ cmd: "export_theme", name: name().trim().normalize("NFC") })
      .then(() => setError(""))
      .catch((e: Error) => setError(sentence(e.message)));
  return (
    <div class="theme-export">
      <span class="setting-text">
        <span class="setting-label">Export</span>
        <span class="setting-note">Saves the theme with your changes as a theme.json in the download folder</span>
      </span>
      <div class="setting-row">
        <input
          class="token-input export-name"
          placeholder="Name"
          aria-label="Name of the exported theme"
          value={name()}
          onInput={(e) => setName(e.currentTarget.value)}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter" && name().trim()) exportTheme();
          }}
        />
        <button class="button primary" disabled={!name().trim()} onClick={exportTheme}>
          Export
        </button>
      </div>
      <Show when={error()}>
        <span class="setting-error" role="alert">
          {error()}
        </span>
      </Show>
      <Show when={ui.themes?.exported} keyed>
        {(exported) =>
          exported.path !== null ? (
            <span class="setting-note theme-exported" role="status">
              Saved as <code class="path">{exported.path}</code>
            </span>
          ) : (
            <span class="setting-error" role="alert">
              {sentence(exported.error ?? "")}
            </span>
          )
        }
      </Show>
    </div>
  );
}

/** "Customize": every token of the variant shown, as overrides of the theme. */
export function ThemeEditor() {
  const [open, setOpen] = createSignal(false);
  const tokens = () => ui.themes?.tokens ?? [];
  return (
    <div class="setting column theme-setting theme-editor">
      <div class="setting-row theme-editor-head">
        <span class="setting-text">
          <span class="setting-label">Customize</span>
          <span class="setting-note">
            Change the {ui.light ? "light" : "dark"} variant's values; a value that makes text hard to read or swaps the meaning of a colour is refused
          </span>
        </span>
        <button class="button" aria-expanded={open()} onClick={() => setOpen(!open())}>
          {open() ? "Done" : "Customize"}
        </button>
      </div>
      <Show when={open()}>
        <For each={GROUPS}>
          {(group) => (
            <section class="token-group">
              <h3>{group.title}</h3>
              <For each={tokens().filter(group.has)}>{(token) => <TokenRow token={token} />}</For>
            </section>
          )}
        </For>
        <div class="setting-row theme-editor-actions">
          <button class="button" onClick={() => send({ cmd: "reset_theme_overrides" })}>
            Reset all changes
          </button>
        </div>
        <ExportTheme />
      </Show>
    </div>
  );
}
