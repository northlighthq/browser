// A build error: a size that is not a whole number of DIP. The build reports it at the element below.

import { layout, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", () => (
  <Window>
    <TopBar height={40.5}>
      <Spacer />
    </TopBar>
  </Window>
));
