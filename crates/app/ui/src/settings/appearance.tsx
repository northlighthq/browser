// Appearance: the theme and the window's layout.

import type { AddressBar } from "../bindings/AddressBar";
import type { SidebarSide } from "../bindings/SidebarSide";
import { send } from "../bridge";
import { SunIcon } from "../icons";
import { ui } from "../store";
import { topBarShown } from "../topbar";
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
