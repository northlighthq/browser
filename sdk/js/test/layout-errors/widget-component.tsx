// A build error: a widget's component in a layout. The build reports it at the element below.

import { Text } from "@northlight/widgets";
import { layout, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", () => (
  <Window>
    <TopBar height={40}>
      <Spacer />
      <Text>Hello</Text>
    </TopBar>
  </Window>
));
