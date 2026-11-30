// A tab's icon: its favicon (or a spinner, or a globe), and its container's dot.

import { Match, Show, Switch } from "solid-js";
import type { Container } from "../bindings/Container";
import type { UiTab } from "../bindings/UiTab";
import { GlobeIcon } from "../icons";
import { FAVICON_PREFIX, ui } from "../store";

/** The container a tab is in, if any. */
export const containerOf = (tab: UiTab): Container | undefined => {
  const session = tab.session;
  return session.kind === "container" ? ui.containers.find((c) => c.id === session.id) : undefined;
};

/** A tab's favicon; a tab in a container carries a dot in the container's colour. */
export function TabIcon(props: { tab: UiTab }) {
  const favicon = () => props.tab.favicon;
  return (
    <span class="tab-icon">
      <Switch
        fallback={
          <span class="favicon blank">
            <GlobeIcon />
          </span>
        }
      >
        <Match when={props.tab.loading}>
          <span class="spinner" role="img" aria-label="Loading" />
        </Match>
        <Match when={favicon()?.startsWith(FAVICON_PREFIX) && favicon()}>
          {(src) => <img class="favicon" alt="" src={src()} />}
        </Match>
      </Switch>
      <Show when={containerOf(props.tab)}>
        {(c) => <span class="container-mark" data-color={c().color} role="img" aria-label={`In container ${c().name}`} />}
      </Show>
    </span>
  );
}
