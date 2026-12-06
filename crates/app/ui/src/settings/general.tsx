// General: what happens at start, where downloads go and the memory budget. Each was a
// category of one or two items; together they are the browser's everyday behaviour, the
// page people open first when they look for "where is the setting for…".

import { GearIcon } from "../components/icons";
import { downloadsSection } from "./downloads";
import { memorySections } from "./memory";
import { registerCategory } from "./registry";
import { startupSection } from "./startup";

registerCategory({
  id: "general",
  title: "General",
  description: "Startup, downloads and memory.",
  icon: GearIcon,
  order: 15,
  sections: () => [startupSection(), downloadsSection(), ...memorySections()],
});
