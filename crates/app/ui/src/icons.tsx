// Stroke icons drawn inline: the page's Content-Security-Policy allows no remote or file
// resources, and one icon set keeps weights consistent.

import type { JSX } from "solid-js";

function Icon(props: { size: number; strokeWidth?: number; children: JSX.Element }) {
  return (
    <svg
      width={props.size}
      height={props.size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width={props.strokeWidth ?? 1.5}
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

export const BackIcon = () => (
  <Icon size={16}>
    <path d="M19 12H5M11 18l-6-6 6-6" />
  </Icon>
);

export const ForwardIcon = () => (
  <Icon size={16}>
    <path d="M5 12h14M13 6l6 6-6 6" />
  </Icon>
);

export const ReloadIcon = () => (
  <Icon size={15}>
    <path d="M20 11a8 8 0 1 0-2.3 5.7" />
    <path d="M20 4v7h-7" />
  </Icon>
);

export const CloseIcon = (props: { size: number }) => (
  <Icon size={props.size} strokeWidth={1.75}>
    <path d="M6 6l12 12M18 6L6 18" />
  </Icon>
);

export const PlusIcon = () => (
  <Icon size={16}>
    <path d="M12 6v12M6 12h12" />
  </Icon>
);

export const PinIcon = () => (
  <Icon size={13} strokeWidth={1.75}>
    <path d="M12 17v5" />
    <path d="M8 3h8l-1 6 3 4H6l3-4z" />
  </Icon>
);

export const SearchIcon = () => (
  <Icon size={14} strokeWidth={1.75}>
    <circle cx="11" cy="11" r="6.5" />
    <path d="M20 20l-4.2-4.2" />
  </Icon>
);

export const LockIcon = () => (
  <Icon size={13} strokeWidth={1.75}>
    <rect x="5" y="11" width="14" height="9" rx="2" />
    <path d="M8 11V8a4 4 0 0 1 8 0v3" />
  </Icon>
);

export const InsecureIcon = () => (
  <Icon size={14} strokeWidth={1.75}>
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 8v5M12 16h.01" />
  </Icon>
);

export const DownloadIcon = () => (
  <Icon size={15}>
    <path d="M12 4v11M7.5 10.5 12 15l4.5-4.5M5 19h14" />
  </Icon>
);

export const HomeIcon = () => (
  <Icon size={15}>
    <path d="M4 10.5 12 4l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z" />
  </Icon>
);

export const SpeakerIcon = () => (
  <Icon size={13}>
    <path d="M4 9.5h3.5L12 6v12l-4.5-3.5H4z" />
    <path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11" />
  </Icon>
);

export const MutedIcon = () => (
  <Icon size={13}>
    <path d="M4 9.5h3.5L12 6v12l-4.5-3.5H4z" />
    <path d="M16 10l4 4M20 10l-4 4" />
  </Icon>
);

export const ChevronUpIcon = () => (
  <Icon size={14}>
    <path d="M7 14l5-5 5 5" />
  </Icon>
);

export const ChevronDownIcon = () => (
  <Icon size={14}>
    <path d="M7 10l5 5 5-5" />
  </Icon>
);

export const SidebarIcon = () => (
  <Icon size={15}>
    <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
    <path d="M9.5 4.5v15" />
  </Icon>
);

export const FolderIcon = () => (
  <Icon size={14}>
    <path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" />
  </Icon>
);

export const SunIcon = () => (
  <Icon size={15}>
    <circle cx="12" cy="12" r="4" />
    <path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6l1.4 1.4M17 17l1.4 1.4M5.6 18.4 7 17M17 7l1.4-1.4" />
  </Icon>
);

export const MoonIcon = () => (
  <Icon size={15}>
    <path d="M19.5 14.5A7.5 7.5 0 0 1 9.5 4.5a7.5 7.5 0 1 0 10 10z" />
  </Icon>
);

export const LayersIcon = () => (
  <Icon size={15}>
    <path d="M12 4 3.5 8.5 12 13l8.5-4.5z" />
    <path d="M3.5 12.5 12 17l8.5-4.5" />
    <path d="M3.5 16.5 12 21l8.5-4.5" />
  </Icon>
);

export const BriefcaseIcon = () => (
  <Icon size={14}>
    <rect x="3.5" y="7.5" width="17" height="12" rx="2" />
    <path d="M9 7.5V5.5a1.5 1.5 0 0 1 1.5-1.5h3A1.5 1.5 0 0 1 15 5.5v2M3.5 12.5h17" />
  </Icon>
);

export const BookIcon = () => (
  <Icon size={14}>
    <path d="M5 4.5h10a3 3 0 0 1 3 3v12H8a3 3 0 0 1-3-3z" />
    <path d="M5 16.5a3 3 0 0 1 3-3h10" />
  </Icon>
);

export const StarIcon = () => (
  <Icon size={14}>
    <path d="m12 4 2.4 5 5.4.6-4 3.7 1.1 5.4L12 16l-4.9 2.7 1.1-5.4-4-3.7 5.4-.6z" />
  </Icon>
);

export const CodeIcon = () => (
  <Icon size={14}>
    <path d="m8.5 8-4 4 4 4M15.5 8l4 4-4 4M13.5 5.5l-3 13" />
  </Icon>
);

export const HeartIcon = () => (
  <Icon size={14}>
    <path d="M12 19.5s-7.5-4.4-7.5-10A4 4 0 0 1 12 7a4 4 0 0 1 7.5 2.5c0 5.6-7.5 10-7.5 10z" />
  </Icon>
);

export const CopyIcon = () => (
  <Icon size={14}>
    <rect x="8.5" y="8.5" width="11" height="11" rx="2" />
    <path d="M15.5 8.5V6.5a2 2 0 0 0-2-2h-7a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h2" />
  </Icon>
);

export const LinkIcon = () => (
  <Icon size={14}>
    <path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1" />
    <path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" />
  </Icon>
);

export const SplitIcon = () => (
  <Icon size={14}>
    <rect x="3.5" y="5" width="17" height="14" rx="2" />
    <path d="M12 5v14" />
  </Icon>
);

/** A panel on the right of a window: developer tools beside the page. */
export const PanelRightIcon = () => (
  <Icon size={14}>
    <rect x="3.5" y="5" width="17" height="14" rx="2" />
    <path d="M14 5v14" />
  </Icon>
);

/** A panel at the bottom of a window: developer tools below the page. */
export const PanelBottomIcon = () => (
  <Icon size={14}>
    <rect x="3.5" y="5" width="17" height="14" rx="2" />
    <path d="M3.5 14h17" />
  </Icon>
);

export const CheckIcon = () => (
  <Icon size={13} strokeWidth={2}>
    <path d="m5 12.5 4.5 4.5L19 7.5" />
  </Icon>
);

export const ChevronRightIcon = () => (
  <Icon size={12} strokeWidth={1.75}>
    <path d="m9 6 6 6-6 6" />
  </Icon>
);

export const GearIcon = () => (
  <Icon size={15}>
    <circle cx="12" cy="12" r="3" />
    <path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" />
  </Icon>
);

/** Private tabs and groups: a hat over a pair of glasses. */
export const IncognitoIcon = (props: { size?: number }) => (
  <Icon size={props.size ?? 13} strokeWidth={1.75}>
    <path d="M3 10.5h18" />
    <path d="M5.5 10.5l1.8-5.3a1 1 0 0 1 1.2-.6l3.5 1 3.5-1a1 1 0 0 1 1.2.6l1.8 5.3" />
    <circle cx="7.5" cy="16" r="2.75" />
    <circle cx="16.5" cy="16" r="2.75" />
    <path d="M10.25 16c1.1-.7 2.4-.7 3.5 0" />
  </Icon>
);

/** Containers: a box. */
export const BoxIcon = () => (
  <Icon size={15}>
    <path d="M12 3.5 4 7.5v9l8 4 8-4v-9z" />
    <path d="M4 7.5l8 4 8-4M12 11.5v9" />
  </Icon>
);

export const EditIcon = () => (
  <Icon size={14}>
    <path d="M4.5 19.5h4l10-10a2.8 2.8 0 0 0-4-4l-10 10z" />
    <path d="M13.5 6.5l4 4" />
  </Icon>
);

export const TrashIcon = () => (
  <Icon size={14}>
    <path d="M4.5 7h15M10 11v6M14 11v6" />
    <path d="M6.5 7l1 12a1.5 1.5 0 0 0 1.5 1.5h6a1.5 1.5 0 0 0 1.5-1.5l1-12M9.5 7V4.5h5V7" />
  </Icon>
);

export const KeyboardIcon = () => (
  <Icon size={15}>
    <rect x="2.5" y="6" width="19" height="12" rx="2.5" />
    <path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M6.5 14h.01M17.5 14h.01M10 14h4" />
  </Icon>
);

export const ShieldIcon = () => (
  <Icon size={13} strokeWidth={1.75}>
    <path d="M12 3l7 3v5c0 4.5-3 8.3-7 10-4-1.7-7-5.5-7-10V6l7-3z" />
  </Icon>
);

export const KeyIcon = (props: { size?: number }) => (
  <Icon size={props.size ?? 16}>
    <circle cx="7.5" cy="15.5" r="4" />
    <path d="M10.4 12.6 19 4M16 7l2.5 2.5M14 9l2 2" />
  </Icon>
);

/** A security key (a USB token with a touch sensor). */
export const TokenIcon = (props: { size?: number }) => (
  <Icon size={props.size ?? 16}>
    <rect x="7" y="2.5" width="10" height="15" rx="3" />
    <path d="M9.5 17.5v3.5h5v-3.5" />
    <circle cx="12" cy="9" r="2.2" />
  </Icon>
);

/** The computer's TPM: a chip. */
export const ChipIcon = (props: { size?: number }) => (
  <Icon size={props.size ?? 16}>
    <rect x="6" y="6" width="12" height="12" rx="2" />
    <rect x="9.5" y="9.5" width="5" height="5" rx="1" />
    <path d="M9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3" />
  </Icon>
);

/** A recovery code: a sheet with lines. */
export const CodeSheetIcon = (props: { size?: number }) => (
  <Icon size={props.size ?? 16}>
    <rect x="5" y="3" width="14" height="18" rx="2.5" />
    <path d="M8.5 8h7M8.5 12h7M8.5 16h4" />
  </Icon>
);

export const SparkleIcon = (props: { size?: number }) => (
  <Icon size={props.size ?? 16}>
    <path d="M12 3.5 13.8 10.2 20.5 12 13.8 13.8 12 20.5 10.2 13.8 3.5 12 10.2 10.2Z" />
  </Icon>
);

export const EyeIcon = () => (
  <Icon size={14}>
    <path d="M2.5 12s3.5-6.5 9.5-6.5 9.5 6.5 9.5 6.5-3.5 6.5-9.5 6.5S2.5 12 2.5 12Z" />
    <circle cx="12" cy="12" r="2.8" />
  </Icon>
);
