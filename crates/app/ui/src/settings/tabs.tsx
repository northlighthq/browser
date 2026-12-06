// Tabs, a section of General (general.tsx): where tabs opened from other tabs go.

import type { LinkTabs } from "../bindings/LinkTabs";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { SettingsSection } from "./registry";

export const tabsSection = (): SettingsSection => ({
  title: "Tabs",
  items: [
    {
      kind: "choice",
      id: "link-tabs",
      label: "Links opened from a tab",
      layout: "list",
      options: [
        {
          value: "in_group",
          label: "In a group with it",
          note: "A tab in no group forms one with the link, named after its site; a pinned tab's links open after the pinned tabs",
        },
        { value: "next_to_opener", label: "Next to it", note: "Right after the tab, in its group if it has one" },
        { value: "at_end", label: "At the end", note: "After the workspace's last tab, in no group" },
      ],
      value: () => ui.settings.linkTabs,
      default: () => ui.defaults?.linkTabs,
      set: (links) => send({ cmd: "set_link_tabs", links: links as LinkTabs }),
    },
  ],
});
