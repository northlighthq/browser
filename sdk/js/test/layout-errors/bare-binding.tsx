// A build error: a setting with several values tested without a value. The build reports
// it at the <Show> below.

import { layout, Omnibox, Show, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", ({ settings }) => (
  <Window>
    <TopBar height={40}>
      <Spacer />
      <Show when={settings.address_bar}>
        <Omnibox />
      </Show>
    </TopBar>
  </Window>
));
