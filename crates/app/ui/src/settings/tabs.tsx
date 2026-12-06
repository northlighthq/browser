// Tabs, a section of General (general.tsx): where tabs opened from other tabs go, and
// what links from other programs do.

import type { LinkTabs } from "../bindings/LinkTabs";
import type { ProgramLinks } from "../bindings/ProgramLinks";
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
    {
      kind: "choice",
      id: "program-links",
      label: "Links from other programs",
      note: "Links a mail client, a chat or another program opens in the browser, also when it starts the browser. Their tabs are marked and kept in the group \"From other apps\". A local HTML file is always asked about",
      keywords: "external applications default browser open with",
      layout: "list",
      options: [
        { value: "ask", label: "Ask before opening", note: "A card names the site; nothing opens until you choose Open" },
        { value: "open", label: "Open", note: "The link opens at once" },
        { value: "refuse", label: "Refuse", note: "Nothing opens; a notice says a link was refused" },
      ],
      value: () => ui.settings.programLinks,
      default: () => ui.defaults?.programLinks,
      set: (mode) => send({ cmd: "set_program_links", mode: mode as ProgramLinks }),
    },
    {
      kind: "range",
      id: "program-links-per-minute",
      label: "Most links from other programs a minute",
      note: "Links past this many in a minute are refused, so a program cannot flood the window",
      min: 1,
      max: 60,
      step: 1,
      format: (n) => (n === 1 ? "1 link" : `${n} links`),
      value: () => ui.settings.programLinksPerMinute,
      default: () => ui.defaults?.programLinksPerMinute,
      set: (n) => send({ cmd: "set_program_links_per_minute", limit: Math.max(1, Math.min(60, Math.round(n))) }),
    },
  ],
});
