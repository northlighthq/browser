// Appearance: the theme, the interface's look and the window's layout.

import { For } from "solid-js";
import type { Accent } from "../bindings/Accent";
import type { AddressBar } from "../bindings/AddressBar";
import type { Corners } from "../bindings/Corners";
import type { Density } from "../bindings/Density";
import type { NewTabPosition } from "../bindings/NewTabPosition";
import type { SidebarSide } from "../bindings/SidebarSide";
import { send } from "../app/bridge";
import { SunIcon } from "../components/icons";
import { ui } from "../app/store";
import { topBarShown } from "../layout/topbar";
import { registerCategory } from "./registry";

/**
 * A small drawing of the window in the chosen layout. The window itself is hidden
 * behind the settings, so this is where a layout change is seen as it happens: its
 * parts glide to their new places.
 */
function LayoutPreview() {
  return (
    <div
      class="layout-preview"
      classList={{ right: ui.settings.sidebarSide === "right", top: topBarShown(), compact: ui.compact }}
      aria-hidden="true"
    >
      <div class="preview-sidebar">
        <span class="preview-address" />
        <span class="preview-tab" />
        <span class="preview-tab" />
        <span class="preview-tab" />
      </div>
      <div class="preview-column">
        <span class="preview-address" />
        <div class="preview-page" />
      </div>
    </div>
  );
}

/** Sends the look with `change` applied over the current choices. */
function setLook(change: Partial<{ accent: Accent; density: Density; corners: Corners; glass: boolean }>) {
  const { accent, density, corners, glass } = ui.settings;
  send({ cmd: "set_appearance", accent, density, corners, glass, ...change });
}

const ACCENTS: { value: Accent; label: string }[] = [
  { value: "blue", label: "Blue" },
  { value: "green", label: "Green" },
  { value: "purple", label: "Purple" },
  { value: "orange", label: "Orange" },
  { value: "pink", label: "Pink" },
  { value: "graphite", label: "Graphite" },
];

/** The accent colours as swatches. */
function AccentSwatches() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Accent colour</span>
        <span class="setting-note">Selections, switches and highlights</span>
      </span>
      <div class="accent-swatches" role="radiogroup" aria-label="Accent colour">
        <For each={ACCENTS}>
          {(a) => (
            <button
              class="accent-swatch"
              classList={{ selected: ui.settings.accent === a.value }}
              data-accent={a.value}
              role="radio"
              aria-checked={ui.settings.accent === a.value}
              aria-label={a.label}
              title={a.label}
              onClick={() => setLook({ accent: a.value })}
            />
          )}
        </For>
      </div>
    </div>
  );
}

registerCategory({
  id: "appearance",
  title: "Appearance",
  description: "How the browser looks.",
  icon: SunIcon,
  order: 10,
  sections: () => [
    {
      items: [
        {
          kind: "choice",
          id: "theme",
          label: "Theme",
          layout: "segmented",
          options: [
            { value: "dark", label: "Dark" },
            { value: "light", label: "Light" },
            { value: "system", label: "System" },
          ],
          value: () => (ui.settings.followSystem ? "system" : ui.light ? "light" : "dark"),
          set: (theme) => {
            const system = theme === "system";
            send({ cmd: "set_follow_system_theme", follow: system });
            const light = system ? !matchMedia("(prefers-color-scheme: dark)").matches : theme === "light";
            send({ cmd: "set_theme", light });
          },
        },
      ],
    },
    {
      title: "Look",
      items: [
        { kind: "custom", id: "accent", label: "Accent colour", render: () => <AccentSwatches /> },
        {
          kind: "choice",
          id: "density",
          label: "Density",
          note: "Text size and the height of rows",
          layout: "segmented",
          options: [
            { value: "compact", label: "Compact" },
            { value: "normal", label: "Normal" },
            { value: "spacious", label: "Spacious" },
          ],
          value: () => ui.settings.density,
          set: (density) => setLook({ density: density as Density }),
        },
        {
          kind: "choice",
          id: "corners",
          label: "Corners",
          layout: "segmented",
          options: [
            { value: "square", label: "Square" },
            { value: "normal", label: "Normal" },
            { value: "round", label: "Round" },
          ],
          value: () => ui.settings.corners,
          set: (corners) => setLook({ corners: corners as Corners }),
        },
        {
          kind: "toggle",
          id: "glass",
          label: "Glass",
          note: "Frosted glass behind the address bar's suggestions and the site cards",
          value: () => ui.settings.glass,
          set: (glass) => setLook({ glass }),
        },
      ],
    },
    {
      title: "Layout",
      items: [
        { kind: "custom", id: "layout-preview", label: "Layout preview", render: () => <LayoutPreview /> },
        {
          kind: "choice",
          id: "address-bar",
          label: "Address bar",
          note: "With the navigation buttons, above the tabs or above the page",
          layout: "segmented",
          options: [
            { value: "sidebar", label: "Sidebar" },
            { value: "top", label: "Top" },
          ],
          value: () => ui.settings.addressBar,
          set: (position) => send({ cmd: "set_address_bar", position: position as AddressBar }),
        },
        {
          kind: "choice",
          id: "sidebar-side",
          label: "Sidebar position",
          layout: "segmented",
          options: [
            { value: "left", label: "Left" },
            { value: "right", label: "Right" },
          ],
          value: () => ui.settings.sidebarSide,
          set: (side) => send({ cmd: "set_sidebar_side", side: side as SidebarSide }),
        },
        {
          kind: "choice",
          id: "new-tab-position",
          label: "New tab button",
          note: "Above the tabs, always in the same place, or after the last tab",
          layout: "segmented",
          options: [
            { value: "top", label: "Top" },
            { value: "bottom", label: "Bottom" },
          ],
          value: () => ui.settings.newTabPosition,
          set: (position) => send({ cmd: "set_new_tab_position", position: position as NewTabPosition }),
        },
        {
          kind: "toggle",
          id: "compact",
          label: "Compact sidebar",
          note: () =>
            topBarShown()
              ? "Icons only; it widens when a sheet needs room"
              : "Icons only; it widens when the address bar or a sheet needs room",
          value: () => ui.compact,
          set: (compact) => send({ cmd: "set_compact", compact }),
        },
      ],
    },
  ],
});
