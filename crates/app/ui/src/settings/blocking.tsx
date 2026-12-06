// Ad blocking: the switch, uBlock Origin's scriptlets and the filter lists (see
// docs/privacy.md). The threat lists are filter lists too, but people look for them as
// protection from malicious sites: they are in security.tsx.

import { Show } from "solid-js";
import type { FilterList } from "../bindings/FilterList";
import { send } from "../app/bridge";
import { ShieldFillIcon } from "../components/icons";
import { ui } from "../app/store";
import { registerCategory, type SettingItem } from "./registry";

/** What the browser reports about filter list `list`. */
export const listState = (list: FilterList) => ui.settings.filters.lists.find((l) => l.list === list);

/** "3 h ago" for a time in seconds since 1970. */
export function ago(seconds: number): string {
  const minutes = Math.max(0, Math.round((Date.now() / 1000 - seconds) / 60));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

/** The state of filter list `list` in a few words: off, updated when, or why not. */
export function listNote(list: FilterList): string {
  const state = listState(list);
  if (!state) return "";
  const updated = state.updated === null ? null : `updated ${ago(state.updated)}`;
  if (state.error) return updated ? `Update failed, using the copy ${updated}: ${state.error}` : `Not available: ${state.error}`;
  if (updated) return `U${updated.slice(1)}`;
  if (!state.enabled) return "Off";
  return ui.settings.filters.updating ? "Downloading" : "Not downloaded yet";
}

/** A toggle for filter list `entry`, noted with its state. */
export const listToggle = (entry: { list: FilterList; name: string }): SettingItem => ({
  kind: "toggle",
  id: `list-${entry.list}`,
  label: entry.name,
  note: () => listNote(entry.list),
  value: () => listState(entry.list)?.enabled ?? false,
  default: () => ui.defaults?.filterLists.includes(entry.list),
  set: (enabled) => send({ cmd: "set_filter_list", list: entry.list, enabled }),
});

function ListsUpdate() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Check the lists for updates</span>
        <Show
          when={ui.settings.filters.error}
          fallback={<span class="setting-note">{ui.settings.filters.updating ? "Updating" : "Also done daily on its own"}</span>}
        >
          {(error) => <span class="setting-error">{error()}</span>}
        </Show>
      </span>
      <button class="button" disabled={ui.settings.filters.updating} onClick={() => send({ cmd: "update_filter_lists" })}>
        Update now
      </button>
    </div>
  );
}

/** What the scriptlet code in use is, or why there is none; and whether it updates. */
function ScriptletsStatus() {
  const status = () => ui.settings.filters.scriptlets;
  const state = () => {
    const s = status();
    if (s.downloading) return "Downloading from uBlock Origin's repository on GitHub";
    if (s.version) return `In use: uBlock Origin ${s.version}, commit ${(s.commit ?? "").slice(0, 12)}, checked before every use`;
    if (!s.enabled) return "Off: nothing is downloaded and no scriptlet runs";
    if (s.error) return "Not in use";
    return "Not downloaded yet";
  };
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">{state()}</span>
        <Show when={status().error}>{(error) => <span class="setting-error">{error()}</span>}</Show>
        <Show when={status().enabled && status().updatesOff}>{(why) => <span class="setting-note">{why()}</span>}</Show>
      </span>
    </div>
  );
}

registerCategory({
  id: "blocking",
  title: "Ad blocking",
  description: "Ads, trackers and the lists that name them.",
  icon: ShieldFillIcon,
  order: 30,
  sections: () => [
    {
      items: [
        {
          kind: "toggle",
          id: "ad-blocking",
          label: "Block ads and trackers",
          note: "By the filter lists below; the shield in the address bar allows a site until the browser closes",
          keywords: "adblock content blocker",
          value: () => ui.settings.adBlocking,
          default: () => ui.defaults?.adBlocking,
          set: (enabled) => send({ cmd: "set_ad_blocking", enabled }),
        },
        {
          kind: "toggle",
          id: "scriptlets",
          label: "Remove video ads and anti-blocker walls with scriptlets",
          note: "Downloads uBlock Origin's scriptlets (GPL version 3) from GitHub and runs them where its lists ask",
          keywords: "youtube ublock",
          value: () => ui.settings.filters.scriptlets.enabled,
          default: () => ui.defaults?.scriptlets,
          set: (enabled) => send({ cmd: "set_scriptlets", enabled }),
        },
        {
          kind: "custom",
          id: "scriptlets-status",
          label: "Scriptlet code",
          keywords: "version commit downloaded",
          render: () => <ScriptletsStatus />,
        },
      ],
      footer:
        "Scriptlets are code by the uBlock Origin authors, downloaded from its repository on GitHub. They run in the " +
        "pages that the uBlock filters and Quick fixes lists name, before the page's own scripts, for example to " +
        "remove the ads in YouTube's videos; turning them on also turns those two lists on. Only files whose SHA-256 " +
        "matches a reviewed release are used.",
    },
    {
      title: "Filter lists",
      items: [
        ...ui.settings.filters.lists.filter((entry) => !entry.threat).map((entry) => listToggle(entry)),
        { kind: "custom", id: "lists-update", label: "Update filter lists now", keywords: "refresh download", render: () => <ListsUpdate /> },
      ],
      footer: "Lists are downloaded over HTTPS and checked before use.",
    },
  ],
});
