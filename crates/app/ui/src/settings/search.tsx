// Search: the search engines and their suggestions (engines.tsx).

import { EngineList, SuggestionToggle, suggestionNote } from "./engines";
import { SearchIcon } from "../components/icons";
import { registerCategory } from "./registry";

registerCategory({
  id: "search",
  title: "Search",
  description: "Where the address bar sends what is not an address.",
  icon: SearchIcon,
  order: 20,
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
      title: "Suggestions",
      items: [
        {
          kind: "custom",
          id: "remote-suggestions",
          label: "Suggestions from the search engine",
          note: suggestionNote,
          render: () => <SuggestionToggle />,
        },
      ],
    },
  ],
});
