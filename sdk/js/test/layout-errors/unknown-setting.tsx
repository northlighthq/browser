// A build error: a test of something that is not a layout setting. The build reports it
// at the <Show> below.

import { eq, layout, Omnibox, Show, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", ({ settings }) => (
  <Window>
    <TopBar height={40}>
      <Spacer />
      {/* @ts-expect-error: the settings have no theme */}
      <Show when={eq(settings.theme, "dark")}>
        <Omnibox />
      </Show>
    </TopBar>
  </Window>
));
