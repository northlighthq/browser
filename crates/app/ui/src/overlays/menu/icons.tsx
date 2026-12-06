// The icons menu rows show, by the name the browser gives (`MenuIcon`).

import type { JSX } from "solid-js";
import type { MenuIcon } from "../../bindings/MenuIcon";
import { BackIcon, BoltIcon, BookIcon, BoxIcon, BriefcaseIcon, ChevronDownIcon, ChevronUpIcon, CloseIcon, CodeIcon, CopyIcon, DownloadIcon, EditIcon, FolderIcon, ForwardIcon, GearIcon, HeartIcon, HomeIcon, IncognitoIcon, LayersIcon, LinkIcon, LockIcon, MutedIcon, PinIcon, PlusIcon, PrinterIcon, ReloadIcon, RestoreIcon, SearchIcon, SidebarIcon, SpeakerIcon, SplitIcon, StarIcon, SunIcon, TrashIcon, WindowIcon } from "../../components/icons";

export const ICONS: Record<MenuIcon, () => JSX.Element> = {
  plus: PlusIcon,
  pin: PinIcon,
  speaker: SpeakerIcon,
  muted: MutedIcon,
  split: SplitIcon,
  group: FolderIcon,
  copy: CopyIcon,
  link: LinkIcon,
  close: () => <CloseIcon size={12} />,
  folder: FolderIcon,
  gear: GearIcon,
  sidebar: SidebarIcon,
  sun: SunIcon,
  back: BackIcon,
  workspace: LayersIcon,
  home: HomeIcon,
  briefcase: BriefcaseIcon,
  book: BookIcon,
  code: CodeIcon,
  star: StarIcon,
  heart: HeartIcon,
  private: () => <IncognitoIcon size={14} />,
  container: BoxIcon,
  lock: LockIcon,
  forward: ForwardIcon,
  reload: ReloadIcon,
  search: SearchIcon,
  download: DownloadIcon,
  edit: EditIcon,
  trash: TrashIcon,
  collapse: ChevronUpIcon,
  expand: ChevronDownIcon,
  bolt: BoltIcon,
  print: PrinterIcon,
  window: WindowIcon,
  history: () => <RestoreIcon />,
};
