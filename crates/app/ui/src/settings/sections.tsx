// The browser's own sections of the settings' sidebar, as tree.ts lays them out, with
// their icons. A record by id, so that a section added to the layout without an icon
// fails the type check.

import type { JSX } from "solid-js";
import {
  ArchiveIcon,
  ChipIcon,
  GearIcon,
  KeyboardIcon,
  PuzzleIcon,
  ReloadIcon,
  SearchIcon,
  ShieldIcon,
  SunIcon,
} from "../components/icons";
import { registerSidebarSection } from "./registry";
import { browserLayout, type BrowserSectionId } from "./tree";

const ICONS: Record<BrowserSectionId, () => JSX.Element> = {
  general: GearIcon,
  appearance: SunIcon,
  search: SearchIcon,
  "privacy-security": ShieldIcon,
  keyboard: KeyboardIcon,
  sync: ReloadIcon,
  "import-backups": () => <ArchiveIcon />,
  advanced: () => <ChipIcon />,
  "manage-plugins": () => <PuzzleIcon />,
};

for (const section of browserLayout().sections) {
  registerSidebarSection({ ...section, icon: ICONS[section.id as BrowserSectionId] });
}
