// General: the browser's everyday behaviour, on three pages: what happens at start,
// where tabs opened from tabs go and the memory budget, and where downloads go.

import { downloadsSection } from "./downloads";
import { memorySections } from "./memory";
import { registerBrowserPage } from "./registry";
import { startupSection } from "./startup";
import { tabsSection } from "./tabs";

registerBrowserPage("startup", {
  description: "What the browser opens when it starts.",
  sections: () => [startupSection()],
});

registerBrowserPage("tabs", {
  description: "Where tabs opened from other tabs go, what links from other programs do, and how much memory background tabs may hold.",
  sections: () => [tabsSection(), ...memorySections()],
});

registerBrowserPage("downloads", {
  description: "Where downloads go, and what happens when a page asks for files.",
  sections: () => [downloadsSection()],
});
