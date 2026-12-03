// A build error: a hook in a layout, which runs no code. The build reports it at the call below.

import { useState } from "@northlight/widgets";
import { layout, Spacer, TopBar, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", () => {
  const [height] = useState(40);
  return (
    <Window>
      <TopBar height={height}>
        <Spacer />
      </TopBar>
    </Window>
  );
});
