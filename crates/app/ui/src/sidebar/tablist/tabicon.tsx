// A tab's icon: its favicon (or a spinner, or a globe), its container's dot, for a tab
// kept active a bolt and, for a tab another program opened, a window symbol.

import { Match, Show, Switch } from "solid-js";
import type { Container } from "../../bindings/Container";
import type { UiTab } from "../../bindings/UiTab";
import { AppWindowIcon, GlobeIcon, LightningMark } from "../../components/icons";
import { faviconOf, ui } from "../../app/store";

/** The container a tab is in, if any. */
export const containerOf = (tab: UiTab): Container | undefined => {
  const session = tab.session;
  return session.kind === "container" ? ui.containers.find((c) => c.id === session.id) : undefined;
};

/**
 * A tab's favicon; a tab in a container carries a dot in the container's colour, a tab
 * kept active (never put to sleep to save memory) a bolt at the opposite corner, and a
 * tab another program opened (ADR 0063) a window symbol on the lower left. The marks sit
 * on the icon, so every place that shows the icon (rows wide or compact, pinned tiles,
 * tab search) shows them, and none of them takes room from the row.
 */
export function TabIcon(props: { tab: UiTab }) {
  const favicon = () => faviconOf(props.tab.id);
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
        <Match when={favicon()}>
          {(src) => <img class="favicon" alt="" src={src()} />}
        </Match>
      </Switch>
      <Show when={props.tab.keep_active}>
        <span class="keep-active-mark" role="img" aria-label="Kept active">
          <LightningMark />
        </span>
      </Show>
      {/* Another program handed its address over: said for as long as the tab is open. */}
      <Show when={props.tab.from_program}>
        <span class="program-mark" role="img" aria-label="Opened by another program" title="Opened by another program">
          <AppWindowIcon size={10} />
        </span>
      </Show>
      <Show when={containerOf(props.tab)}>
        {(c) => <span class="container-mark" data-color={c().color} role="img" aria-label={`In container ${c().name}`} />}
      </Show>
    </span>
  );
}
