// Links to other programs: which schemes a page's links may hand to another program
// after asking, and which the browser refuses (`navigation::external`, ADR 0080). The
// defaults are the browser's; only the user's changes are kept. Drawn on a page of its
// own in Advanced and as sections of Settings › Chromium, from the same state.

import type { SchemePolicy } from "../bindings/SchemePolicy";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import { registerBrowserPage, type SettingItem, type SettingsSection } from "./registry";

const set = (scheme: string, policy: SchemePolicy | null) => send({ cmd: "set_external_scheme", scheme, policy });

const refusedByDefault = (scheme: string) =>
  ui.externalSchemes?.refusedByDefault.some((r) => r.scheme === scheme) ?? false;

/** Schemes asked about by default that the user refuses. */
const alsoRefused = () =>
  Object.entries(ui.externalSchemes?.overrides ?? {})
    .filter(([scheme, policy]) => policy === "refuse" && !refusedByDefault(scheme))
    .map(([scheme]) => scheme);

/** The sections, with `prefix` before their titles (the Chromium page names the topic). */
export function externalLinkSections(prefix = ""): SettingsSection[] {
  const schemes = ui.externalSchemes;
  if (!schemes) return [];
  const refused: SettingItem[] = schemes.refusedByDefault.map((r) => ({
    kind: "choice",
    id: `scheme-${r.scheme}`,
    label: `${r.scheme}:`,
    note: () => r.reason,
    keywords: "external program protocol handler scheme",
    layout: "segmented",
    options: [
      { value: "refuse", label: "Refuse" },
      { value: "ask", label: "Ask" },
    ],
    value: () => ui.externalSchemes?.overrides[r.scheme] ?? "refuse",
    default: () => "refuse",
    set: (v) => set(r.scheme, v === "refuse" ? null : "ask"),
  }));
  const also: SettingItem = {
    kind: "list",
    id: "also-refused",
    label: "Also refuse",
    note: "Schemes that are asked about by default, written without the colon (zoommtg); a link to one is then refused",
    keywords: "external program protocol handler scheme block",
    value: alsoRefused,
    default: () => [],
    set: (list) => {
      const before = alsoRefused();
      for (const scheme of list.filter((s) => !before.includes(s))) set(scheme.toLowerCase().replace(/:$/, ""), "refuse");
      for (const scheme of before.filter((s) => !list.includes(s))) set(scheme, null);
    },
    maxItems: 100,
    input: "text",
  };
  return [
    { title: `${prefix}Asked about`, items: [also] },
    {
      title: `${prefix}Refused by default`,
      items: refused,
      footer:
        "Their programs have been used against people from a link. A one-letter scheme is a drive (c:/…) and is always refused.",
    },
  ];
}

registerBrowserPage("external-links", {
  description:
    "Links on pages to programs outside the browser: mail, calls, meetings. Each asks before anything opens; the schemes below are refused.",
  sections: () => externalLinkSections(),
});
