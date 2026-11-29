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
