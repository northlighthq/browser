// Privacy: ad and tracker blocking, and the filter lists.

import { Show } from "solid-js";
import type { FilterList } from "../bindings/FilterList";
import { send } from "../bridge";
import { LockIcon } from "../icons";
import { ui } from "../store";
import { registerCategory, type SettingItem } from "./registry";

const listState = (list: FilterList) => ui.settings.filters.lists.find((l) => l.list === list);

/** "3 hours ago" for a time in seconds since 1970. */
function ago(seconds: number): string {
  const minutes = Math.max(0, Math.round((Date.now() / 1000 - seconds) / 60));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

function listNote(list: FilterList): string {
  const state = listState(list);
  if (!state) return "";
  const updated = state.updated === null ? null : `updated ${ago(state.updated)}`;
  if (state.error) return updated ? `Update failed, using the copy ${updated}: ${state.error}` : `Not available: ${state.error}`;
  if (updated) return `U${updated.slice(1)}`;
  if (!state.enabled) return "Off";
  return ui.settings.filters.updating ? "Downloading" : "Not downloaded yet";
}

function ListsUpdate() {
  return (
    <div class="setting">
      <span class="setting-text">
        <span class="setting-label">Lists are checked for updates daily</span>
        <Show
          when={ui.settings.filters.error}
          fallback={<span class="setting-note">{ui.settings.filters.updating ? "Updating" : "Downloaded over HTTPS and checked before use"}</span>}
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

registerCategory({
  id: "privacy",
  title: "Privacy",
  description: "What pages and trackers can do.",
  icon: LockIcon,
  order: 40,
  sections: () => [
    {
      title: "Blocking",
      items: [
        {
          kind: "toggle",
          id: "ad-blocking",
          label: "Block ads and trackers",
          note: "Requests and page elements that the filter lists below match. The shield in the address bar allows ads on a site until the browser closes",
          value: () => ui.settings.adBlocking,
          set: (enabled) => send({ cmd: "set_ad_blocking", enabled }),
        },
      ],
    },
    {
      title: "Filter lists",
      items: [
        ...ui.settings.filters.lists.map(
          (entry): SettingItem => ({
            kind: "toggle",
            id: `list-${entry.list}`,
            label: entry.name,
            note: () => listNote(entry.list),
            value: () => listState(entry.list)?.enabled ?? false,
            set: (enabled) => send({ cmd: "set_filter_list", list: entry.list, enabled }),
          }),
        ),
        { kind: "custom", id: "lists-update", label: "Update filter lists now", render: () => <ListsUpdate /> },
      ],
    },
  ],
});
