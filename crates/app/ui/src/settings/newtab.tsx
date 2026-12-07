// Appearance, New tab page (ADR 0071): when animated backgrounds move, and the way to
// the page's own edit mode, where its widgets, layout and background are chosen.

import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { LandingMotion } from "../bindings/LandingMotion";
import { registerBrowserPage } from "./registry";

function Customize() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Widgets, layout and background</span>
        <span class="setting-note">
          Chosen on the page itself. Each workspace can have a page of its own. Notes and to-do lists are kept on this device, not
          encrypted and never synced. Private tabs and containers show only the clock and search.
        </span>
      </span>
      <button class="button primary" onClick={() => send({ cmd: "customize_new_tab" })}>
        Customize
      </button>
    </div>
  );
}

registerBrowserPage("new-tab-page", {
  description: "What a new tab shows. Nothing on it is fetched from the internet unless a plugin you allowed does.",
  sections: () => [
    {
      items: [
        {
          kind: "custom",
          id: "customize",
          label: "Widgets, layout and background",
          keywords: "new tab landing widgets layout background notes to-do clock",
          render: () => <Customize />,
        },
        {
          kind: "choice",
          id: "motion",
          label: "Animated backgrounds move",
          note: "Always still when the system asks for reduced motion",
          layout: "segmented",
          options: [
            { value: "always", label: "Always" },
            { value: "on_mains", label: "When plugged in" },
            { value: "never", label: "Never" },
          ],
          value: () => ui.settings.landingMotion,
          default: () => ui.defaults?.landingMotion,
          set: (motion) => send({ cmd: "set_landing_motion", motion: motion as LandingMotion }),
        },
      ],
    },
  ],
});
