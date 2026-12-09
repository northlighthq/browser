// Chromium: the options of the browser's catalog of Chromium features and preferences
// (`system::flags`), and what cannot be changed, with the reason. Features apply at the
// next start; preferences at once. See docs/chromium-flags.md.

import { For } from "solid-js";
import type { ChromiumCategory } from "../bindings/ChromiumCategory";
import type { UiChromiumOption } from "../bindings/UiChromiumOption";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { externalLinkSections } from "./externallinks";
import { ConfirmButton } from "./items";
import { registerBrowserPage, type SettingItem, type SettingsSection } from "./registry";

const SECTIONS: { category: ChromiumCategory; title: string }[] = [
  { category: "performance", title: "Speed and memory" },
  { category: "security", title: "Security" },
  { category: "rendering", title: "Graphics" },
  { category: "web_platform", title: "Web platform" },
];

const set = (id: string, on: boolean | null) => send({ cmd: "set_chromium_option", id, on });

/** The option's note: what it does, then what it undoes and when it applies. */
function note(o: UiChromiumOption): string {
  const parts = [o.description];
  if (o.overrides) parts.push(o.overrides);
  if (o.pending) parts.push("Applies when the browser starts again");
  else if (o.restart) parts.push("Applies at the next start");
  return parts.join(". ");
}

/** "Default (on)" or "Default (Chromium decides)" for a feature's three-way control. */
function defaultLabel(o: UiChromiumOption): string {
  if (o.baseline === "chromium") return "Default";
  return o.baseline === "on" ? "Default (on)" : "Default (off)";
}

function item(o: UiChromiumOption): SettingItem {
  // A preference has a known default value, so it is a switch; a feature can be left to
  // Chromium, which decides per build, so it has a third position.
  if (!o.restart) {
    return {
      kind: "toggle",
      id: o.id,
      label: o.label,
      note: () => note(o),
      value: () => (o.choice ?? o.baseline === "on"),
      default: () => o.baseline === "on",
      set: (on) => set(o.id, on === (o.baseline === "on") ? null : on),
    };
  }
  return {
    kind: "choice",
    id: o.id,
    label: o.label,
    layout: "segmented",
    note: () => note(o),
    options: [
      { value: "default", label: defaultLabel(o) },
      { value: "on", label: "On" },
      { value: "off", label: "Off" },
    ],
    value: () => (o.choice === null ? "default" : o.choice ? "on" : "off"),
    default: () => "default",
    set: (v) => set(o.id, v === "default" ? null : v === "on"),
  };
}

function Status() {
  const changed = () => ui.chromium?.options.filter((o) => o.choice !== null).length ?? 0;
  const pending = () => ui.chromium?.options.filter((o) => o.pending).length ?? 0;
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">
          {ui.chromium?.safeMode
            ? "Safe mode: no feature chosen here was applied at this start"
            : pending()
              ? `${pending()} ${pending() === 1 ? "change waits" : "changes wait"} for the browser to start again`
              : "Only the options below can be changed"}
        </span>
        <span class="setting-note">
          A choice that keeps the browser from starting is undone by starting it once with --safe-mode
        </span>
      </span>
      <ConfirmButton
        label="Reset all"
        question={`Put the ${changed() === 1 ? "option" : `${changed()} options`} changed here back to their defaults?`}
        disabled={changed() === 0}
        onConfirm={() => send({ cmd: "reset_chromium_options" })}
      />
    </div>
  );
}

function Refused() {
  return (
    <For each={ui.chromium?.refused ?? []}>
      {(group) => (
        <div class="setting">
          <span class="setting-text">
            <span class="setting-label">{group.title}</span>
            <span class="setting-note">{group.reason}</span>
            <span class="setting-note">{group.names.join(", ")}</span>
          </span>
        </div>
      )}
    </For>
  );
}

registerBrowserPage("chromium", {
  description: "Features and preferences of the engine, from a list the browser checked.",
  sections: () => {
    const chromium = ui.chromium;
    if (!chromium) return [];
    const sections: SettingsSection[] = [
      {
        items: [
          { kind: "custom", id: "status", label: "Chromium options", keywords: "reset safe mode flags features", render: () => <Status /> },
        ],
      },
    ];
    for (const { category, title } of SECTIONS) {
      const items = chromium.options.filter((o) => o.category === category).map(item);
      if (items.length) sections.push({ title, items });
    }
    sections.push(...externalLinkSections("Links to other programs: "));
    sections.push({
      title: "Cannot be changed",
      items: [
        {
          kind: "custom",
          id: "refused",
          label: "Cannot be changed",
          keywords: [...(chromium.refused ?? []).flatMap((g) => [g.title, g.reason, ...g.names])].join(" "),
          render: () => <Refused />,
        },
      ],
    });
    return sections;
  },
});
