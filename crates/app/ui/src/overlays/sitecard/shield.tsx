// The shield card: what blocking did on this page, and the site's exception.

import { For, Show } from "solid-js";
import type { ShieldCard } from "../../bindings/ShieldCard";
import type { UiSiteCard } from "../../bindings/UiSiteCard";
import { ShieldIcon } from "../../components/icons";
import { Count, Fold, Hero, sessionNote, Stat } from "./parts";
import { Component } from "./components";

export function ShieldBody(props: { card: UiSiteCard; shield: ShieldCard }) {
  const s = () => props.shield;
  const protecting = () => s().enabled && !s().allowed;
  const title = () =>
    !s().enabled ? "Blocking is off" : s().allowed ? "Ads allowed on this site" : s().requests === 0 ? "Nothing to block" : "Trackers blocked";
  return (
    <>
      <Hero icon={<ShieldIcon />} title={title()} site={props.card.site} session={props.card.session} />
      <div class="card-stats">
        <Stat value={s().requests} label={s().requests === 1 ? "request" : "requests"} />
        <Stat value={s().hosts} label={s().hosts === 1 ? "host" : "hosts"} />
        <Stat value={s().thirdPartyHosts} label="third-party" />
      </div>
      {/* With nothing blocked, the figures already say so: no empty hosts list. */}
      <For each={s().sections.filter((section) => section.id !== "browser.hosts" || s().hosts > 0)}>
        {(section) => (
          <Fold
            id={section.id}
            title={section.title}
            folded={section.folded}
            plugin={section.plugin}
            summary={
              section.id === "browser.hosts" && s().hosts > 0 ? (
                <Count value={s().hosts} />
              ) : section.id === "browser.site" ? (
                protecting() ? (s().hidingOff ? "Blocking, not hiding" : "On") : "Off"
              ) : undefined
            }
          >
            <Component node={section.node} section={section.id} token={props.card.token} />
          </Fold>
        )}
      </For>
      <Show when={sessionNote(props.card.session)}>{(note) => <p class="card-note">{note()}</p>}</Show>
    </>
  );
}
