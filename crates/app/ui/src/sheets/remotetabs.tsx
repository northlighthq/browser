// "On other devices" in the history sheet: the open tabs of the user's other devices,
// as sync last brought them (shell/syncing.rs, `remote_tabs`), each device a section
// that folds, its tabs under their workspaces as that device arranges them. A row opens
// its page in a new tab here; nothing of the other device's windows is merged into this
// one's. Shown only while sync carries open tabs; the sheet's search filters it too.

import { createMemo, createSignal, For, Show } from "solid-js";
import type { UiRemoteDevice } from "../bindings/UiRemoteDevice";
import type { UiRemoteTab } from "../bindings/UiRemoteTab";
import type { UiRemoteTabs } from "../bindings/UiRemoteTabs";
import { send } from "../app/bridge";
import { ChevronRightIcon, GlobeIcon, MonitorIcon, PinIcon } from "../components/icons";

const [remote, setRemote] = createSignal<UiRemoteTabs | null>(null);

/** Takes the browser's list of the other devices' tabs. */
export const onRemoteTabs = (message: UiRemoteTabs) => setRemote(message);

/** Asks the browser for the other devices' tabs again. */
export const askRemoteTabs = () => send({ cmd: "list_remote_tabs" });

/** Devices the user folded, by id; they stay folded while the page lives. */
const [folded, setFolded] = createSignal<ReadonlySet<string>>(new Set());

function hostOf(url: string) {
  try {
    return new URL(url).host.replace(/^www\./, "");
  } catch {
    return url;
  }
}

/** "5 min ago" for a time in ms since 1970. */
function ago(ms: number) {
  const minutes = Math.max(0, Math.round((Date.now() - ms) / 60_000));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

function matches(tab: UiRemoteTab, words: string) {
  return !words || tab.title.toLowerCase().includes(words) || tab.url.toLowerCase().includes(words);
}

function Row(props: { tab: UiRemoteTab; open: (url: string) => void }) {
  return (
    <div class="visit remote-tab" title={props.tab.url}>
      <button class="visit-open" data-remote-tab={props.tab.url} onClick={() => props.open(props.tab.url)}>
        <span class="visit-icon">{props.tab.pinned ? <PinIcon /> : <GlobeIcon />}</span>
        <span class="visit-text">
          <span class="visit-title">{props.tab.title || hostOf(props.tab.url)}</span>
          <span class="visit-host">{hostOf(props.tab.url)}</span>
        </span>
        <Show when={props.tab.group}>
          {(group) => (
            <span class="remote-tab-group" data-color={group().color} title={`In the group ${group().name}`}>
              {group().name}
            </span>
          )}
        </Show>
      </button>
    </div>
  );
}

function Device(props: { device: UiRemoteDevice; words: string; open: (url: string) => void }) {
  const isFolded = () => folded().has(props.device.id);
  const toggle = () =>
    setFolded((before) => {
      const next = new Set(before);
      if (!next.delete(props.device.id)) next.add(props.device.id);
      return next;
    });
  const workspaces = createMemo(() =>
    props.device.workspaces
      .map((w) => ({ name: w.name, tabs: w.tabs.filter((t) => matches(t, props.words)) }))
      .filter((w) => w.tabs.length > 0),
  );
  const count = () => props.device.workspaces.reduce((n, w) => n + w.tabs.length, 0);
  const shown = () => (props.words ? workspaces().length > 0 : true);
  return (
    <Show when={shown()}>
      <section class="remote-device" classList={{ folded: isFolded() && !props.words }}>
        <button class="remote-device-head" aria-expanded={!isFolded() || !!props.words} onClick={toggle}>
          <span class="remote-device-chevron" aria-hidden="true">
            <ChevronRightIcon />
          </span>
          <MonitorIcon size={14} />
          <span class="remote-device-name">{props.device.name || "Another device"}</span>
          <span class="remote-device-note">
            {props.device.error ? "Not shown" : `${count()} ${count() === 1 ? "tab" : "tabs"}`}
            {props.device.lastSeen !== null ? ` · ${ago(props.device.lastSeen)}` : ""}
          </span>
        </button>
        <div class="remote-device-body">
          <div class="remote-device-inner">
            <Show when={props.device.error}>{(error) => <p class="remote-device-error">{error()}</p>}</Show>
            <For each={workspaces()}>
              {(w) => (
                <>
                  <Show when={props.device.workspaces.length > 1}>
                    <div class="history-day remote-workspace">{w.name}</div>
                  </Show>
                  <For each={w.tabs}>{(tab) => <Row tab={tab} open={props.open} />}</For>
                </>
              )}
            </For>
            <Show when={props.device.more > 0 && !props.words}>
              <div class="history-more">
                {props.device.more} more {props.device.more === 1 ? "tab" : "tabs"} open there
              </div>
            </Show>
          </div>
        </div>
      </section>
    </Show>
  );
}

/** The other devices' tabs matching `query`, for the history sheet. */
export function RemoteTabs(props: { query: string; open: (url: string) => void }) {
  const words = () => props.query.trim().toLowerCase();
  const devices = () => (remote()?.on ? (remote()?.devices ?? []) : []);
  return (
    <Show when={remote()?.on}>
      <div class="remote-tabs" aria-label="Tabs on other devices" role="group">
        <div class="history-day">On other devices</div>
        <For
          each={devices()}
          fallback={<div class="remote-empty">Tabs open on your other devices show here once they sync them</div>}
        >
          {(device) => <Device device={device} words={words()} open={props.open} />}
        </For>
      </div>
    </Show>
  );
}
