// Search & address bar: the search engines and their suggestions (engines.tsx), and how
// the address bar shows an address. Where the address bar sits is in Layout.

import { send } from "../app/bridge";
import { ui } from "../app/store";
import { EngineList, SuggestionToggle, suggestionNote } from "./engines";
import { registerBrowserPage } from "./registry";

registerBrowserPage("search", {
  description: "Where the address bar sends what is not an address, and what it shows while you type.",
  sections: () => [
    {
      title: "Search engine",
      items: [
        {
          kind: "custom",
          id: "engine",
          label: "Search engine",
          note: "Add, edit or remove engines and their keywords",
          render: () => <EngineList />,
        },
      ],
    },
    {
      title: "Address bar",
      items: [
        {
          kind: "custom",
          id: "remote-suggestions",
          label: "Suggestions from the search engine",
          note: suggestionNote,
          render: () => <SuggestionToggle />,
        },
        {
          kind: "toggle",
          id: "address-colours",
          label: "Address colours",
          note: "The site, path and query take a tint of their own while the pointer is over the address bar",
          value: () => ui.settings.addressColours,
          default: () => ui.defaults?.addressColours,
          set: (on) => send({ cmd: "set_address_colours", on }),
        },
      ],
    },
  ],
});
