// A build error: a value the setting never has, which TypeScript lets through (`eq`
// widens it to a string). The build reports it at the <Show> below.

import { eq, layout, Omnibox, Show, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", ({ settings }) => (
  <Window>
    <TopBar height={40}>
      <Spacer />
      <Show when={eq(settings.address_bar, "bottom")}>
        <Omnibox />
      </Show>
    </TopBar>
  </Window>
));
