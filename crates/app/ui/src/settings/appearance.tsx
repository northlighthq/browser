// Appearance: Themes (the theme and the interface's look), Layout (the window's
// layout) and Accessibility (contrast, density and caret browsing, from shortcuts.tsx).

import type { AddressBar } from "../bindings/AddressBar";
import type { Corners } from "../bindings/Corners";
import type { Density } from "../bindings/Density";
import type { NewTabPosition } from "../bindings/NewTabPosition";
import type { SidebarSide } from "../bindings/SidebarSide";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { topBarShown } from "../layout/topbar";
import { registerBrowserPage } from "./registry";
import { readingSection } from "./shortcuts";
import { AccentSwatches, ThemeEditor, ThemeGallery } from "./themes";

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

/** Makes one appearance choice; the others stay as they are. */
function setLook(change: Partial<{ density: Density; corners: Corners; glass: boolean }>) {
  send({ cmd: "set_appearance", accent: null, density: null, corners: null, glass: null, ...change });
}

registerBrowserPage("themes", {
  description: "The browser's colours and shapes. Pages keep their own.",
  sections: () => [
    {
      title: "Theme",
      items: [
        { kind: "custom", id: "themes", label: "Theme", render: () => <ThemeGallery /> },
        {
          kind: "choice",
          id: "theme",
          label: "Light or dark",
          layout: "segmented",
          options: [
            { value: "dark", label: "Dark" },
            { value: "light", label: "Light" },
            { value: "system", label: "System" },
          ],
          value: () => (ui.settings.followSystem ? "system" : ui.light ? "light" : "dark"),
          default: () => ui.defaults ? (ui.defaults.followSystem ? "system" : ui.defaults.light ? "light" : "dark") : undefined,
          set: (theme) => {
            const system = theme === "system";
            send({ cmd: "set_follow_system_theme", follow: system });
            const light = system ? !matchMedia("(prefers-color-scheme: dark)").matches : theme === "light";
            send({ cmd: "set_theme", light });
          },
        },
        { kind: "custom", id: "customize", label: "Customize", render: () => <ThemeEditor /> },
      ],
    },
    {
      title: "Look",
      items: [
        { kind: "custom", id: "accent", label: "Accent colour", render: () => <AccentSwatches /> },
        {
          kind: "choice",
          id: "corners",
          label: "Corners",
          note: "Normal keeps the theme's own",
          layout: "segmented",
          options: [
            { value: "square", label: "Square" },
            { value: "normal", label: "Normal" },
            { value: "round", label: "Round" },
          ],
          value: () => ui.settings.corners ?? "",
          default: () => ui.defaults?.corners ?? undefined,
          set: (corners) => setLook({ corners: corners as Corners }),
        },
        {
          kind: "toggle",
          id: "glass",
          label: "Glass",
          note: "Frosted glass behind the address bar's suggestions and the site cards",
          value: () => ui.settings.glass,
          default: () => ui.defaults?.glass,
          set: (glass) => setLook({ glass }),
        },
      ],
    },
  ],
});

registerBrowserPage("layout", {
  description: "Where the sidebar, the address bar and the new tab button sit.",
  sections: () => [
    {
      items: [
        { kind: "custom", id: "layout-preview", label: "Layout preview", render: () => <LayoutPreview /> },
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
          default: () => ui.defaults?.sidebarSide,
          set: (side) => send({ cmd: "set_sidebar_side", side: side as SidebarSide }),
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
          default: () => ui.defaults?.compact,
          set: (compact) => send({ cmd: "set_compact", compact }),
        },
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
          default: () => ui.defaults?.addressBar,
          set: (position) => send({ cmd: "set_address_bar", position: position as AddressBar }),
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
          default: () => ui.defaults?.newTabPosition,
          set: (position) => send({ cmd: "set_new_tab_position", position: position as NewTabPosition }),
        },
      ],
    },
  ],
});

registerBrowserPage("accessibility", {
  description: "Contrast, text size and reading pages with the keyboard.",
  sections: () => [
    {
      title: "Seeing",
      items: [
        {
          kind: "toggle",
          id: "high-contrast",
          label: "High contrast when the system asks",
          note: () =>
            ui.settings.systemContrast
              ? ui.settings.followSystemContrast
                ? "The system asks for more contrast: the High contrast theme is in use"
                : "The system asks for more contrast"
              : "Uses the High contrast theme while the system asks for more contrast or forces its colours",
          value: () => ui.settings.followSystemContrast,
          default: () => ui.defaults?.followSystemContrast,
          set: (follow) => send({ cmd: "set_follow_system_contrast", follow }),
        },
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
          default: () => ui.defaults?.density,
          set: (density) => setLook({ density: density as Density }),
        },
      ],
      footer: "Animations follow the system's reduced motion setting.",
    },
    readingSection(),
  ],
});
