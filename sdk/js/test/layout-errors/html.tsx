// A build error: an HTML element in a layout. The build reports it at the element below.

import { layout, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", () => (
  <Window>
    <TopBar height={40}>
      <Spacer />
      {/* @ts-expect-error: there are no HTML elements */}
      <div>Hello</div>
    </TopBar>
  </Window>
));
